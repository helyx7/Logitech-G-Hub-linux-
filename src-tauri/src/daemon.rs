//! `openghub --daemon`: the profiles without the window.
//!
//! Devices without onboard memory forget their settings when they sleep, and
//! remapped buttons need a program to act on them. This runs the same device
//! layer as the app with no GTK or WebKit, as a systemd user service.
//!
//! Only one of the two may drive the hardware. The app holds a lock file for
//! as long as it lives and sends `PAUSE` when it starts; the daemon then drops
//! its handles without touching the devices, and takes over again on `RESUME`
//! or once the lock is free, so a crashed app does not leave it paused.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::hidpp::{Error, Result};
use crate::profiles::Store;
use crate::remap::{Action, Injector};
use crate::state::{ButtonEvent, DeviceManager};

pub const FLAG: &str = "--daemon";
const UNIT: &str = "openghub-daemon.service";
/// A scan and a profile apply may be under way when a command arrives.
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
/// How often to look for devices that were asleep during the last scan.
pub const ARRIVAL_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonStatus {
    pub running: bool,
    pub service_enabled: bool,
    pub socket_path: String,
}

// ---------------------------------------------------------------------------
// Socket protocol: one command per line, one line back
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Ping,
    Pause,
    Resume,
    Reload,
    Status,
}

impl Command {
    pub fn parse(line: &str) -> Option<Self> {
        Some(match line.trim() {
            "PING" => Command::Ping,
            "PAUSE" => Command::Pause,
            "RESUME" => Command::Resume,
            "RELOAD" => Command::Reload,
            "STATUS" => Command::Status,
            _ => return None,
        })
    }
}

fn runtime_file(runtime_dir: Option<PathBuf>, uid: u32, name: &str, ext: &str) -> PathBuf {
    match runtime_dir.filter(|d| d.is_absolute()) {
        Some(dir) => dir.join(format!("{name}.{ext}")),
        None => PathBuf::from(format!("/tmp/{name}-{uid}.{ext}")),
    }
}

fn runtime_path(name: &str, ext: &str) -> PathBuf {
    runtime_file(std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from), uid(), name, ext)
}

fn uid() -> u32 {
    // SAFETY: getuid cannot fail and touches no memory.
    unsafe { libc::getuid() }
}

pub fn socket_path() -> PathBuf {
    runtime_path("openghub-daemon", "sock")
}

/// Sends one command and returns the reply line.
fn send_to(path: &Path, command: &str) -> std::io::Result<String> {
    // In the /tmp fallback somebody else could have put a socket there.
    if std::fs::symlink_metadata(path)?.uid() != uid() {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "the daemon socket belongs to another user"));
    }
    let mut stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
    stream.set_write_timeout(Some(REPLY_TIMEOUT))?;
    stream.write_all(format!("{command}\n").as_bytes())?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply)?;
    Ok(reply.trim_end().to_string())
}

/// Sends a command to a running daemon; true when it answered `OK`.
pub fn request(command: &str) -> bool {
    send_to(&socket_path(), command).is_ok_and(|r| r == "OK")
}

pub fn is_running() -> bool {
    send_to(&socket_path(), "PING").is_ok_and(|r| r == "PONG")
}

/// Answers the commands of one connection until it closes.
fn serve(stream: UnixStream, handle: &dyn Fn(Command) -> String) {
    let _ = stream.set_read_timeout(Some(REPLY_TIMEOUT));
    let Ok(mut writer) = stream.try_clone() else { return };
    let mut reader = BufReader::new(stream);
    loop {
        // Commands are one word; a longer line is not one of ours.
        let mut line = String::new();
        match reader.by_ref().take(64).read_line(&mut line) {
            Ok(n) if n > 0 => {}
            _ => return,
        }
        let reply = match Command::parse(&line) {
            Some(command) => handle(command),
            None => "ERR unknown command".to_string(),
        };
        if writeln!(writer, "{reply}").is_err() {
            return;
        }
    }
}

/// Binds the socket, replacing one a dead daemon left behind.
fn bind(path: &Path) -> Result<UnixListener> {
    if send_to(path, "PING").is_ok_and(|r| r == "PONG") {
        return Err(Error::other("the OpenGHub daemon is already running"));
    }
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(Error::other(format!("could not replace {}: {e}", path.display())));
        }
        _ => {}
    }
    let listener = UnixListener::bind(path).map_err(|e| Error::other(format!("could not bind {}: {e}", path.display())))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| Error::other(format!("could not protect {}: {e}", path.display())))?;
    Ok(listener)
}

// ---------------------------------------------------------------------------
// The app's lock
// ---------------------------------------------------------------------------

/// Held by the app while it runs; the kernel frees it however the app ends.
pub struct AppLock(#[allow(dead_code)] File);

fn try_lock(path: &Path) -> Option<AppLock> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    // SAFETY: flock on a descriptor we own.
    (unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(AppLock(file))
}

/// Takes the app's lock. `None` when another window already holds it.
pub fn lock_app() -> Option<AppLock> {
    let path = runtime_path("openghub-app", "lock");
    // The daemon holds it for an instant whenever it looks; try again.
    (0..5).find_map(|attempt| {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        try_lock(&path)
    })
}

/// Asks a running daemon to let go of the devices, and waits until it has.
pub fn pause() {
    if request("PAUSE") {
        log::info!("the daemon released the devices");
    }
}

fn app_is_running() -> bool {
    let path = runtime_path("openghub-app", "lock");
    path.exists() && try_lock(&path).is_none()
}

// ---------------------------------------------------------------------------
// Signals
// ---------------------------------------------------------------------------

static SIGNAL_PIPE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_signal(_: libc::c_int) {
    // Only async-signal-safe calls are allowed here.
    unsafe { libc::write(SIGNAL_PIPE.load(Ordering::Relaxed), [1u8].as_ptr().cast(), 1) };
}

/// Runs `f` on its own thread at the first SIGTERM or SIGINT. The next one
/// ends the process the usual way, in case `f` hangs.
pub fn on_termination(f: impl FnOnce() + Send + 'static) {
    let Ok((mut reader, writer)) = UnixStream::pair() else {
        log::warn!("no signal pipe; devices are not handed back on SIGTERM");
        return;
    };
    SIGNAL_PIPE.store(std::os::fd::IntoRawFd::into_raw_fd(writer), Ordering::Relaxed);
    // SAFETY: a zeroed sigaction is valid, and the handler above is signal-safe.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
        action.sa_flags = libc::SA_RESTART | libc::SA_RESETHAND;
        for signal in [libc::SIGTERM, libc::SIGINT] {
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }
    std::thread::spawn(move || {
        if reader.read_exact(&mut [0u8]).is_ok() {
            f();
        }
    });
}

// ---------------------------------------------------------------------------
// The daemon
// ---------------------------------------------------------------------------

struct Daemon {
    manager: DeviceManager,
    store: Store,
    injector: Arc<Injector>,
    /// `PAUSE` was received and not undone.
    paused: AtomicBool,
    /// The daemon may touch the devices right now.
    active: AtomicBool,
    /// Scan and apply at the next turn.
    rescan: AtomicBool,
    /// Held while scanning and applying, so `PAUSE` answers only afterwards.
    work: Mutex<()>,
}

impl Daemon {
    fn handle(&self, command: Command) -> String {
        match command {
            Command::Ping => "PONG".into(),
            Command::Pause => {
                self.paused.store(true, Ordering::SeqCst);
                let _work = self.work.lock();
                self.let_go();
                "OK".into()
            }
            Command::Resume => {
                self.paused.store(false, Ordering::SeqCst);
                "OK".into()
            }
            Command::Reload => {
                let _work = self.work.lock();
                self.store.reload();
                self.rescan.store(true, Ordering::SeqCst);
                "OK".into()
            }
            Command::Status => serde_json::to_string(&status(true)).unwrap_or_default(),
        }
    }

    fn let_go(&self) {
        if self.active.swap(false, Ordering::SeqCst) {
            log::info!("paused: the devices are free for the app");
        }
        self.manager.close_handles();
        self.injector.release_all();
    }

    /// One turn of the main loop. Returns whether the daemon has the devices.
    fn turn(&self, app_seen: &mut bool, last_look: &mut Instant, nodes: &mut Vec<String>) -> bool {
        let _work = self.work.lock();
        if app_is_running() {
            *app_seen = true;
            if self.active.load(Ordering::SeqCst) {
                self.let_go();
            }
            return false;
        }
        if std::mem::take(app_seen) {
            // It quit or crashed; either way its PAUSE is over.
            self.paused.store(false, Ordering::SeqCst);
        }
        if self.paused.load(Ordering::SeqCst) {
            return false;
        }
        if !self.active.swap(true, Ordering::SeqCst) {
            self.store.reload();
            self.rescan.store(true, Ordering::SeqCst);
        }

        let now = hidraw_nodes();
        if *nodes != now || last_look.elapsed() >= ARRIVAL_INTERVAL {
            *nodes = now;
            *last_look = Instant::now();
            if self.manager.devices_changed() {
                self.rescan.store(true, Ordering::SeqCst);
            }
        }
        let woke = self.manager.poll_watch();
        if self.rescan.swap(false, Ordering::SeqCst) {
            let found = self.manager.refresh();
            crate::state::save_cached_snapshots(&found);
            log::info!("{} device(s)", found.len());
            self.apply(None);
        } else {
            for id in woke {
                log::info!("{id}: back, applying its settings");
                let _ = self.manager.refresh_device(&id);
                self.apply(Some(&id));
            }
        }
        let cfg = self.store.get();
        self.manager.keep_alive_tick(|snap| crate::device_settings(&cfg, snap).keep_alive_min.unwrap_or(0));
        true
    }

    fn apply(&self, only: Option<&str>) {
        let cfg = self.store.get();
        crate::apply_hardware(&self.manager, &cfg, only);
        for snap in self.manager.snapshots() {
            if snap.online && snap.capabilities.lighting && only.map_or(true, |o| o == snap.id) {
                crate::write_zone_lighting(&self.manager, &cfg, &snap.id, None);
            }
        }
    }

    fn pump(&self) {
        for ev in self.manager.pump_button_events() {
            let Some(action) = ev.action.as_ref() else { continue };
            if let Err(e) = self.perform(&ev, action) {
                log::warn!("assignment on {} failed: {e}", ev.device_id);
            }
        }
    }

    fn perform(&self, ev: &ButtonEvent, action: &Action) -> std::io::Result<()> {
        if self.injector.perform(&crate::macro_key(ev), action, ev.pressed)? {
            return Ok(());
        }
        if matches!(action, Action::ProfileNext) {
            if ev.pressed && crate::select_next_profile(&self.store) {
                self.apply(None);
            }
        } else {
            crate::change_dpi(&self.manager, &self.store, &ev.device_id, action, ev.pressed);
        }
        Ok(())
    }
}

/// The hidraw nodes present; a change means something was plugged in or out.
pub fn hidraw_nodes() -> Vec<String> {
    let mut nodes: Vec<String> = std::fs::read_dir("/sys/class/hidraw")
        .map(|dir| dir.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    nodes.sort_unstable();
    nodes
}

/// Runs until SIGTERM or SIGINT.
pub fn run() -> Result<()> {
    let path = socket_path();
    let listener = bind(&path)?;
    let daemon = Arc::new(Daemon {
        manager: DeviceManager::headless(),
        store: Store::load(),
        injector: Arc::new(Injector::new()),
        paused: AtomicBool::new(false),
        active: AtomicBool::new(false),
        rescan: AtomicBool::new(false),
        work: Mutex::new(()),
    });

    let stop = Arc::new(AtomicBool::new(false));
    let main = std::thread::current();
    on_termination({
        let stop = Arc::clone(&stop);
        move || {
            stop.store(true, Ordering::SeqCst);
            main.unpark();
        }
    });

    let server = Arc::clone(&daemon);
    let main = std::thread::current();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let daemon = Arc::clone(&server);
            let main = main.clone();
            std::thread::spawn(move || {
                serve(stream, &|command| {
                    let reply = daemon.handle(command);
                    main.unpark();
                    reply
                })
            });
        }
    });

    let pump = Arc::clone(&daemon);
    std::thread::spawn(move || loop {
        // Parked while nothing is remapped, which includes being paused.
        pump.manager.wait_for_plans();
        std::thread::sleep(Duration::from_millis(4));
        if pump.active.load(Ordering::SeqCst) {
            pump.pump();
        }
    });

    log::info!("daemon listening on {}", path.display());
    let (mut app_seen, mut last_look, mut nodes) = (false, Instant::now(), hidraw_nodes());
    while !stop.load(Ordering::SeqCst) {
        daemon.turn(&mut app_seen, &mut last_look, &mut nodes);
        std::thread::park_timeout(Duration::from_secs(1));
    }

    let _work = daemon.work.lock();
    if daemon.active.swap(false, Ordering::SeqCst) {
        crate::flush_onboard(&daemon.manager, &daemon.store.get());
        daemon.manager.release_devices();
    }
    daemon.injector.release_all();
    let _ = std::fs::remove_file(&path);
    log::info!("daemon stopped");
    Ok(())
}

// ---------------------------------------------------------------------------
// The systemd user service
// ---------------------------------------------------------------------------

fn systemctl(args: &[&str]) -> std::io::Result<std::process::Output> {
    std::process::Command::new("systemctl").arg("--user").args(args).output()
}

fn status(running: bool) -> DaemonStatus {
    DaemonStatus {
        running,
        service_enabled: systemctl(&["is-enabled", "--quiet", UNIT]).is_ok_and(|o| o.status.success()),
        socket_path: socket_path().display().to_string(),
    }
}

pub fn current_status() -> DaemonStatus {
    status(is_running())
}

/// The AppImage if that is how we were started, otherwise this executable.
fn exec_path() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()) {
        return Ok(p);
    }
    std::env::current_exe().map_err(|e| Error::other(format!("cannot find the executable: {e}")))
}

fn unit_path() -> Result<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|config| config.join("systemd/user").join(UNIT))
        .ok_or_else(|| Error::other("neither XDG_CONFIG_HOME nor HOME is set"))
}

/// The unit text. `%` and quotes are special to systemd, so they are escaped.
fn unit(exec: &str) -> String {
    let exec = exec.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%").replace('$', "$$");
    format!(
        "[Unit]\n\
         Description=OpenGHub device daemon\n\
         \n\
         [Service]\n\
         ExecStart=\"{exec}\" {FLAG}\n\
         Restart=on-failure\n\
         RestartSec=3\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    )
}

/// Installs and starts the user service, or stops and removes it.
pub fn set_service(enabled: bool) -> Result<DaemonStatus> {
    if crate::sandbox::in_flatpak() {
        return Err(Error::other("the background service is not available in the Flatpak"));
    }
    let run = |args: &[&str]| -> Result<()> {
        let out = systemctl(args).map_err(|e| Error::other(format!("could not run systemctl: {e}")))?;
        if out.status.success() {
            return Ok(());
        }
        Err(Error::other(format!("systemctl {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim())))
    };
    let path = unit_path()?;
    if enabled {
        let packaged = Path::new("/usr/lib/systemd/user").join(UNIT).is_file();
        if !packaged {
            let exec = exec_path()?;
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| Error::other(format!("could not create {}: {e}", dir.display())))?;
            }
            std::fs::write(&path, unit(&exec.to_string_lossy()))
                .map_err(|e| Error::other(format!("could not write {}: {e}", path.display())))?;
        }
        run(&["daemon-reload"])?;
        run(&["enable", "--now", UNIT])?;
        // Report it as running once it answers. It stays off the devices by
        // itself, because this app holds the lock.
        let deadline = Instant::now() + Duration::from_secs(3);
        while !is_running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
    } else {
        run(&["disable", "--now", UNIT])?;
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(Error::other(format!("could not remove {}: {e}", path.display())));
            }
            _ => {}
        }
        run(&["daemon-reload"])?;
    }
    Ok(current_status())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("openghub-{name}-{}", std::process::id()))
    }

    #[test]
    fn commands_parse() {
        assert_eq!(Command::parse("PING\n"), Some(Command::Ping));
        assert_eq!(Command::parse("RELOAD\r\n"), Some(Command::Reload));
        assert_eq!(Command::parse("ping"), None);
        assert_eq!(Command::parse(""), None);
    }

    #[test]
    fn socket_path_follows_the_runtime_dir() {
        let at = |dir: Option<&str>| runtime_file(dir.map(PathBuf::from), 1000, "openghub-daemon", "sock");
        assert_eq!(at(Some("/run/user/1000")), PathBuf::from("/run/user/1000/openghub-daemon.sock"));
        assert_eq!(at(None), PathBuf::from("/tmp/openghub-daemon-1000.sock"));
        assert_eq!(at(Some("relative")), PathBuf::from("/tmp/openghub-daemon-1000.sock"));
    }

    #[test]
    fn socket_answers_every_command() {
        let path = scratch("socket.sock");
        // A stale file from a dead daemon is replaced.
        std::fs::write(&path, "").unwrap();
        let listener = bind(&path).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);

        let daemon = Arc::new(Daemon {
            manager: DeviceManager::headless(),
            store: Store::scratch(scratch("config.json")),
            injector: Arc::new(Injector::new()),
            paused: AtomicBool::new(false),
            active: AtomicBool::new(false),
            rescan: AtomicBool::new(false),
            work: Mutex::new(()),
        });
        let server = Arc::clone(&daemon);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                serve(stream, &|c| server.handle(c));
            }
        });

        assert_eq!(send_to(&path, "PING").unwrap(), "PONG");
        assert!(bind(&path).is_err(), "a live daemon keeps its socket");
        assert_eq!(send_to(&path, "PAUSE").unwrap(), "OK");
        assert!(daemon.paused.load(Ordering::SeqCst));
        assert_eq!(send_to(&path, "RESUME").unwrap(), "OK");
        assert!(!daemon.paused.load(Ordering::SeqCst));
        assert_eq!(send_to(&path, "RELOAD").unwrap(), "OK");
        assert!(daemon.rescan.load(Ordering::SeqCst));
        let status: DaemonStatus = serde_json::from_str(&send_to(&path, "STATUS").unwrap()).unwrap();
        assert!(status.running);
        assert!(send_to(&path, "FORMAT C:").unwrap().starts_with("ERR"));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn app_lock_is_exclusive_and_freed_on_drop() {
        let path = scratch("app.lock");
        let held = try_lock(&path).expect("free");
        assert!(try_lock(&path).is_none());
        drop(held);
        assert!(try_lock(&path).is_some());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn status_and_unit_match_the_contract() {
        let s = DaemonStatus { running: true, service_enabled: false, socket_path: "/x".into() };
        assert_eq!(serde_json::to_string(&s).unwrap(), r#"{"running":true,"serviceEnabled":false,"socketPath":"/x"}"#);
        let text = unit("/opt/50% off/openghub");
        assert!(text.contains("ExecStart=\"/opt/50%% off/openghub\" --daemon\n"));
        assert!(text.contains("WantedBy=default.target"));
    }
}
