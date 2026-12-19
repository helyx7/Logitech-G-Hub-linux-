# MAP — OpenGHub (helyx7 fork of Slyvan25/OpenGHub)
Updated: 2026-12-19

## What it is
Linux-native Logitech G HUB. Tauri 2 app: Rust backend talks HID++ 2.0 over hidraw, Svelte 5 frontend.

## Run / build / test
- install for real: `logitech update` (runs `scripts/update.sh`: pull, merge upstream + push only if you can push to origin, rebuild, reinstall; Arch only)
- dev against hardware: `npm run tauri dev`
- browser only (mock backend `src/lib/mock.ts`): `npm run dev`
- build packages: `npm run tauri build`
- test: `cd src-tauri && cargo test` and `npm run check`

## Layout
- `src-tauri/src/lib.rs` — Tauri setup, module list, background loops
- `src-tauri/src/daemon.rs` — headless mode (`openghub --daemon`): device scan, profiles, lighting and scripts with no window; runs as the systemd **user** service `openghub-daemon.service`
- `src-tauri/src/commands.rs` — every `#[tauri::command]` the UI calls
- `src-tauri/src/state.rs` — app state, device registry, profile apply/restore
- `src-tauri/src/hidpp/` — HID++ protocol: `mod.rs` transport, `features.rs`, `onboard.rs` (on-board memory), `registry.rs` (known devices)
- `src-tauri/src/profiles.rs` — config.json load/persist (`write_lock` around save; read error other than NotFound blocks saving; `Store::with(|c| ..)` reads without cloning, don't call the store inside it)
- `src-tauri/src/lightsync.rs`, `animation.rs` — lighting, screen sampling (PipeWire portal)
- `src-tauri/src/remap.rs`, `uinput.rs`, `keymap.rs`, `text.rs`, `recorder.rs` — button remaps, macros, key injection
- `src-tauri/src/gamemode.rs` — keyboard grab in game mode
- `src-tauri/src/scripting.rs` — Lua (mlua) G HUB script runtime, sandboxed (`new_sandboxed_lua`: no os/io/package/debug), abort hook on stop
- `src-tauri/src/firmware.rs`, `depot.rs` — firmware download and DFU flashing (`is_plain_file_name` guards names; no hash = refuse to flash)
- `src-tauri/src/games.rs`, `apps.rs`, `artwork.rs` — game detection, app DB, device pictures
- `src-tauri/src/permissions.rs`, `sandbox.rs` — udev rule install, Flatpak host calls
- `src-tauri/src/wheel/` — racing wheels + force feedback
- `src-tauri/examples/` — CLI debug tools (`probe`, `diag`, `onboard`, …): `cargo run --example probe`
- `src/lib/api.ts` — frontend wrapper around Tauri commands
- `src/lib/stores/` — Svelte state (devices, config, ui, artwork)
- `src/lib/views/` — device tabs (Lighting, Assignments, Sensitivity, DeviceSettings, wheel views)
- `src/lib/components/` — shared UI pieces
- `src/routes/` — pages (home, device/[id]/[tab], games, profiles, community, settings)
- `packaging/` — udev rule `70-openghub.rules`, daemon unit `openghub-daemon.service` (installed to `/usr/lib/systemd/user/`), Arch PKGBUILDs (`arch-source/` = `openghub-local` used by `logitech update`), Flatpak
- `scripts/logitech` — the `logitech` command (symlinked into `~/.local/bin`); `logitech daemon status|start|stop|restart|enable|disable` wraps `systemctl --user … openghub-daemon.service`
- `docs/` — GUIDE, development, hidpp, permissions, profiles, lighting, wheels, flathub

## Where to change things
- new device / feature support → `src-tauri/src/hidpp/registry.rs`, `features.rs`
- new UI action → command in `commands.rs` + wrapper in `src/lib/api.ts` + mock in `src/lib/mock.ts`
- permissions / udev → `packaging/70-openghub.rules`, `src-tauri/src/permissions.rs`
- headless daemon / persistence across close & reboot → `src-tauri/src/daemon.rs`, `packaging/openghub-daemon.service`, `scripts/logitech` (`daemon` case)
- release version → `scripts/bump-version.sh`

## Gotchas
- plain `cargo build` makes a dev binary that expects Vite on port 1420; use `npm run tauri ...`.
- `vite.config.js` warms the client graph on purpose (unstyled-component race, see `docs/development.md`).
- Remotes: push as helyx7; `upstream` = Slyvan25/OpenGHub.
- `logitech update` keeps cargo output in `~/.cache/openghub-target` (warm rebuilds, thin LTO, tests skipped); delete it to force a cold build.
- Startup: device scan + `apply_all_profiles` run in the background after the window shows; UI waits via `deviceStore.load(false)`. First paint must stay under ~0.5 s: scan is fast and artwork/profiles come from cache — never block the first paint on a fresh scan or a network fetch.
- Daemon: `openghub --daemon` is headless (same binary, no window). The unit is a systemd **user** service (`/usr/lib/systemd/user/openghub-daemon.service`); always `systemctl --user`, and `enable`/`disable` pass `--now` so they also start/stop immediately. Keep `logitech daemon` and the unit name in sync.
- Device notes: MX Master 4 (`0xB042`) — SmartShift, Hi-Res + Thumb wheel, haptics, Easy-Switch, `0x1B04` remappable buttons; MX Keys S (`0xB378`, BT) — backlight auto-off after 15 min (the keep-alive timer holds it on), Fn-lock, Easy-Switch, `0x1B04` remaps; G502 X PLUS (`0x4099`) — on-board memory is flash-synced to the device on exit.
- Background loops sleep when idle (button pump parks with no remaps, wheel loop 1 s with no wheel, lightsync waits on Notify); keep that when adding loops.
- `src/lib/views/DeviceSettings.svelte` release notes go through a DOMParser allowlist; never render remote HTML another way.

## History & next
- Session history + decisions: Obsidian `~/Note-Zoko/Work/OpenGHub/History.md` (this map is linked there as `MAP.md`).
- Open work: `gh issue list -R helyx7/Logitech-G-Hub-linux-` (label `next-session`).
