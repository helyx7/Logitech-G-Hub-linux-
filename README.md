<p align="center">
  <img src="static/logo.svg" width="96" alt="OpenGHub logo">
</p>

<h1 align="center">OpenGHub</h1>

<p align="center">
  Logitech G HUB for Linux — open source, native, no kernel module.<br>
  DPI, polling rate, LIGHTSYNC, button assignments, macros, on-board profiles, MX Master 4 (SmartShift &amp; haptics), MX Keys S (15-min backlight &amp; keep-awake), G502 X PLUS, racing wheels with force feedback, Lua scripting, firmware updates, fast startup, and a background persistence daemon.
</p>

<p align="center">
  <a href="https://github.com/helyx7/Logitech-G-Hub-linux-/commits/master"><img alt="Fork updated" src="https://img.shields.io/github/last-commit/helyx7/Logitech-G-Hub-linux-?label=fork%20updated"></a>
  <a href="https://github.com/Slyvan25/OpenGHub/releases/latest"><img alt="Upstream" src="https://img.shields.io/github/v/release/Slyvan25/OpenGHub?label=upstream"></a>
  <img alt="Platform" src="https://img.shields.io/badge/platform-Linux-lightgrey">
  <img alt="Stack" src="https://img.shields.io/badge/stack-Tauri%202%20%C2%B7%20Svelte%205%20%C2%B7%20Rust-00a9e0">
  <img alt="HID++ 2.0" src="https://img.shields.io/badge/HID%2B%2B%202.0-MX%20%26%20G%20Series-00c693">
  <a href="LICENSE"><img alt="MIT" src="https://img.shields.io/badge/license-MIT-blue"></a>
</p>

<p align="center">
  <img src="docs/screenshots/devices.png" width="860" alt="OpenGHub's device list">
</p>

| G502 X PLUS button callouts | MX Master 4 side profile & Actions Ring |
| :---: | :---: |
| <img src="docs/screenshots/assignments.png" width="420" alt="G502 X PLUS front button callouts"> | <img src="docs/screenshots/mx-master-4.png" width="420" alt="MX Master 4 side profile and Actions Ring"> |
| **MX Keys S direct keycap mapping** | **MX Keys S Backlight & 15-min Keep-Awake** |
| <img src="docs/screenshots/mx-keys-s.png" width="420" alt="MX Keys S keycap mapping"> | <img src="docs/screenshots/lighting.png" width="420" alt="MX Keys S Backlight and Power"> |

---

<p align="center">
  <a href="docs/GUIDE.md"><b>📘 Beginner guide</b></a> ·
  <a href="#which-install-should-i-pick"><b>⚡ Install</b></a> ·
  <a href="#what-you-get"><b>✨ Features</b></a> ·
  <a href="#troubleshooting"><b>🛠 Troubleshooting</b></a>
</p>

> [!NOTE]
> **About this repository.** This is helyx7's copy of [Slyvan25/OpenGHub](https://github.com/Slyvan25/OpenGHub), kept with its full history and MIT licence. All credit for the code goes to the original author, Silvan Paul. OpenGHub is not affiliated with or endorsed by Logitech.
>
> Changes in this copy:
> - **Bluetooth & MX series support**: **MX Keys S** (`0xB378`, Bluetooth) — backlight with 15-min timeout + keep-alive, Fn-lock, Easy-Switch, `0x1B04` key remaps; **MX Master 4** (`0xB042`, Logi Bolt receiver / Bluetooth) — SmartShift, Hi-Res & Thumb wheel, Haptic Sense, Easy-Switch, `0x1B04` button remaps.
> - **Settings persist after close & reboot**: on-board flash sync on exit for `0x8100` devices (G502 X PLUS, G502 LIGHTSPEED) + headless `openghub --daemon` systemd user service (`logitech daemon enable`) with wake re-apply (`0x1D4B`) for MX devices.
> - **Fast startup & fluid UI**: instant boot from cached devices, <0.5 s parallel HID discovery, non-blocking IPC, and studio lighting/callout polish.
> - **Automatic front & side renders**: downloads official Logitech CDN renders (`logitech images`) for G502 X PLUS, MX Master 4, MX Keys S, MX Master 3S, G Pro X Superlight 2, and G915 with measured button callouts.
> - **One-command updates**: `logitech update` pulls, merges upstream, rebuilds, reinstalls, and restarts the daemon; fixed Arch package + [beginner guide](docs/GUIDE.md).

OpenGHub talks to Logitech peripherals directly over **HID++ 2.0** through `hidraw`, the way G HUB does on Windows — so the things the device itself supports work exactly as they do there, and the things G HUB does in software are done here in userspace. Built with Tauri 2, Svelte 5 and Rust.

## Which install should I pick?

| Your system | Best choice | Gets this copy's fixes? | How you update |
| --- | --- | --- | --- |
| Arch, CachyOS, Manjaro, EndeavourOS | [Build this copy with `logitech update`](#arch-option-a-this-copy-built-from-source) | Yes | `logitech update` |
| Arch, CachyOS, Manjaro, EndeavourOS | [Official `openghub-bin` package](#arch-option-b-the-official-release-openghub-bin) | No | `git pull`, then `makepkg -si` |
| Debian, Ubuntu, Mint, Pop!_OS | [Official `.deb`](#debian-ubuntu-mint-pop_os) | No | Install the newer `.deb` |
| Debian, Ubuntu, Mint, Pop!_OS | [Build this copy from source](#build-this-copy-from-source-debian-ubuntu-fedora) | Yes | `git pull`, rebuild |
| Fedora, RHEL | [Official `.rpm`](#fedora-rhel) | No | Install the newer `.rpm` |
| Fedora | [Build this copy from source](#build-this-copy-from-source-debian-ubuntu-fedora) | Yes | `git pull`, rebuild |
| openSUSE | [Official `.rpm` (untested)](#opensuse), or Flatpak / AppImage | No | Install the newer file |
| Any other distribution | [Flatpak](#flatpak-any-distribution) or [AppImage](#appimage-any-distribution) | No | Download the newer file |

"This copy's fixes" means the MX series, persistence daemon, fast startup, front/side renders, and one-command update changes listed above. The official packages come from the [original project's latest release](https://github.com/Slyvan25/OpenGHub/releases/latest) (v0.1.4 at the time of writing).

After any install, do the [one-time device access setup](#one-time-setup-device-access): on most installs that is only "unplug and replug your device".

## Arch, CachyOS, Manjaro, EndeavourOS

### Arch option A: this copy, built from source

This is the recommended way. It builds a real pacman package called `openghub-local`, so pacman can remove it cleanly.

**Install**

```sh
sudo pacman -S --needed git base-devel rust nodejs npm      # build tools, one time
git clone https://github.com/helyx7/Logitech-G-Hub-linux-.git ~/work/Logitech-G-Hub-linux-
mkdir -p ~/.local/bin
ln -sf ~/work/Logitech-G-Hub-linux-/scripts/logitech ~/.local/bin/logitech
logitech update          # builds and installs (asks for your password)
logitech images          # optional: download front/side renders for connected devices
logitech daemon enable   # optional: keep settings & remaps active after close/reboot
```

The first build takes a few minutes. Then unplug and replug your device (or its receiver). Open the app: search **logitech** in your app launcher, or type `logitech`.

If you use `rustup` instead of the `rust` package, that works too: the script only needs `cargo`.

**Update**

```sh
logitech update
```

It pulls the newest version of this repository, rebuilds only what changed, and reinstalls. If nothing changed, it says so and stops. Restart OpenGHub after an update.

> [!TIP]
> **One command for everyone.** If you own the repository, `logitech update` also merges the original project and pushes the result to GitHub. If you cloned someone else's copy, it sees you have no push access and just follows that copy, which already contains the original project's work. `logitech update --help` lists all options.

`logitech update` stops, changing nothing, when you have uncommitted edits in the repository. `git status` shows them.

**Uninstall**

```sh
sudo pacman -R openghub-local     # removes the app and its udev rule
rm -f ~/.local/bin/logitech       # removes the terminal shortcut
```

Optional, for the LIGHTSYNC screen sampler and audio visualizer:

```sh
sudo pacman -S --needed gstreamer gst-plugin-pipewire libpulse
```

<details>
<summary>Owner only: pulling updates from the original project by hand</summary>

```sh
git remote add upstream https://github.com/Slyvan25/OpenGHub.git   # once
git pull upstream master && git push origin master
```
</details>

### Arch option B: the official release (`openghub-bin`)

This installs the unmodified original v0.1.4 release, without this copy's fixes.

**Install**

```sh
sudo pacman -S --needed git base-devel
git clone https://github.com/helyx7/Logitech-G-Hub-linux-.git ~/work/Logitech-G-Hub-linux-
cd ~/work/Logitech-G-Hub-linux-/packaging/arch
makepkg -si
```

**Update.** You only get a new version when the `PKGBUILD` in this repository is updated:

```sh
cd ~/work/Logitech-G-Hub-linux- && git pull
cd packaging/arch && makepkg -si
```

**Uninstall**

```sh
sudo pacman -R openghub-bin
```

Options A and B replace each other. When you switch, pacman asks to remove the other one: answer **y**.

<details>
<summary>Why not the PKGBUILD from the release page or the AUR?</summary>

The `PKGBUILD` attached to the v0.1.4 release fails in `package()`: it copies the udev rule onto itself, and `install` refuses that ("are the same file"). It also skips the checksum. The copy in `packaging/arch/` fixes both, and adds launcher keywords so searching "logitech" finds the app. The `openghub-bin` AUR package is not published yet.
</details>

## Debian, Ubuntu, Mint, Pop!_OS

The release packages are built on Ubuntu 22.04. They need glibc 2.35 or newer (Ubuntu 22.04+, Debian 12+, Mint 21+, Pop!_OS 22.04+).

**Install.** Download `OpenGHub_x.y.z_amd64.deb` from the [latest release](https://github.com/Slyvan25/OpenGHub/releases/latest). Then, in the folder where you saved it:

```sh
sudo apt install ./OpenGHub_*_amd64.deb
```

The package installs the udev rule and reloads udev for you. Unplug and replug your device, then start **OpenGHub** from your app launcher.

**Update.** Download the newer `.deb` and run the same `sudo apt install ./OpenGHub_*_amd64.deb`. Keep only one `.deb` in that folder, so the `*` matches one file.

**Uninstall**

```sh
sudo apt remove open-g-hub
```

(`open-g-hub` is the real package name inside the `.deb`.)

Optional, for the LIGHTSYNC screen sampler and audio visualizer (the `.deb` recommends these, so apt usually adds them):

```sh
sudo apt install gstreamer1.0-tools gstreamer1.0-pipewire pulseaudio-utils
```

## Fedora, RHEL

**Install.** Download `OpenGHub-x.y.z-1.x86_64.rpm` from the [latest release](https://github.com/Slyvan25/OpenGHub/releases/latest). Then, in the folder where you saved it:

```sh
sudo dnf install ./OpenGHub-*.rpm
```

The package installs the udev rule and reloads udev for you. Unplug and replug your device, then start **OpenGHub** from your app launcher.

**Update.** Download the newer `.rpm` and run the same `sudo dnf install ./OpenGHub-*.rpm`. Keep only one `.rpm` in that folder.

**Uninstall**

```sh
sudo dnf remove open-g-hub
```

The `.rpm` needs WebKitGTK 4.1 (`webkit2gtk4.1`). RHEL has not been tested here. If dnf cannot find that package, use the [Flatpak](#flatpak-any-distribution) or the [AppImage](#appimage-any-distribution).

## openSUSE

The release lists the `.rpm` for openSUSE too, but it has not been tested there. Its dependencies use Fedora's package names (`systemd-libs`, `webkit2gtk4.1`, `libayatana-appindicator-gtk3`), so zypper may report them as missing.

```sh
sudo zypper install ./OpenGHub-*.rpm     # install or update
sudo zypper remove open-g-hub            # uninstall
```

If zypper complains about missing dependencies, use the [Flatpak](#flatpak-any-distribution) or the [AppImage](#appimage-any-distribution) instead. A source build is possible, but this repository does not list openSUSE's development package names: you need the openSUSE equivalents of the Fedora list below.

## Build this copy from source (Debian, Ubuntu, Fedora)

This gives you this copy's fixes on a non-Arch system. You build a normal `.deb` or `.rpm` and install it, so the udev rule comes with it.

`logitech update` is **Arch-only**: it uses `makepkg` and `pacman`. On other systems, update with the manual steps below.

**1. Build tools (one time)**

Debian, Ubuntu, Mint, Pop!_OS (same list as the CI workflow):

```sh
sudo apt install git curl libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libudev-dev libssl-dev build-essential pkg-config patchelf
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh     # installs Rust; pick the default
. "$HOME/.cargo/env"
```

Fedora:

```sh
sudo dnf install git webkit2gtk4.1-devel libsoup3-devel libayatana-appindicator-gtk3-devel librsvg2-devel systemd-devel openssl-devel gcc patchelf rust cargo nodejs npm
```

You need **Rust 1.77+** and **Node 20+**. Check with `cargo --version` and `node --version`. Debian and Ubuntu often ship an older Node: if `node --version` is missing or below v20, install Node 20 or newer from [nodejs.org](https://nodejs.org/) first.

**2. Get the code**

```sh
git clone https://github.com/helyx7/Logitech-G-Hub-linux-.git ~/work/Logitech-G-Hub-linux-
cd ~/work/Logitech-G-Hub-linux-
```

**3. Build and install**

Debian, Ubuntu, Mint, Pop!_OS:

```sh
npm ci
npm run tauri build -- --bundles deb
sudo apt install ./src-tauri/target/release/bundle/deb/OpenGHub_*_amd64.deb
```

Fedora:

```sh
npm ci
npm run tauri build -- --bundles rpm
sudo dnf install ./src-tauri/target/release/bundle/rpm/OpenGHub-*.rpm
```

The first build takes several minutes. Then unplug and replug your device.

**Update**

Debian, Ubuntu, Mint, Pop!_OS:

```sh
cd ~/work/Logitech-G-Hub-linux-
git pull
rm -rf src-tauri/target/release/bundle      # drop old packages so * matches one file
npm ci
npm run tauri build -- --bundles deb
sudo apt install --reinstall ./src-tauri/target/release/bundle/deb/OpenGHub_*_amd64.deb
```

Fedora:

```sh
cd ~/work/Logitech-G-Hub-linux-
git pull
rm -rf src-tauri/target/release/bundle      # drop old packages so * matches one file
npm ci
npm run tauri build -- --bundles rpm
sudo dnf install ./src-tauri/target/release/bundle/rpm/OpenGHub-*.rpm
```

The version number often stays the same between commits. If dnf then says the package is already installed, run `sudo dnf reinstall` with the same path. Restart OpenGHub after an update.

**Uninstall:** `sudo apt remove open-g-hub` or `sudo dnf remove open-g-hub`. You can then delete the `~/work/Logitech-G-Hub-linux-` folder.

## Flatpak (any distribution)

The Flatpak is the same program as the `.deb`, in a sandbox. It is not on Flathub yet, so you install the file from the release. It needs the GNOME 50 runtime from Flathub.

**Install.** Download `OpenGHub_x.y.z.flatpak` from the [latest release](https://github.com/Slyvan25/OpenGHub/releases/latest). Then, in the folder where you saved it:

```sh
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak install --user flathub org.gnome.Platform//50
flatpak install --user OpenGHub_*.flatpak
flatpak run io.github.slyvan25.OpenGHub
```

On first start the app offers to install device access. Click **Install** and enter your password. Then unplug and replug your device.

**Update.** Download the newer `.flatpak` and run `flatpak install --user OpenGHub_*.flatpak` again.

**Uninstall**

```sh
flatpak uninstall --user io.github.slyvan25.OpenGHub
```

The udev rule the app installed stays on the system. To remove it, see [Removing the udev rule](#removing-the-udev-rule).

## AppImage (any distribution)

**Install.** Download `OpenGHub_x.y.z_amd64.AppImage` from the [latest release](https://github.com/Slyvan25/OpenGHub/releases/latest). Then, in the folder where you saved it:

```sh
chmod +x OpenGHub_*.AppImage
./OpenGHub_*.AppImage
```

On first start the app offers to install device access. Click **Install** and enter your password. Then unplug and replug your device.

**Update.** Download the newer AppImage, make it executable the same way, and delete the old file. If you use *Launch at startup*, turn it off and on again in the new version: the startup entry points to the AppImage's file path.

**Uninstall.** Delete the AppImage file. To remove the udev rule too, see [Removing the udev rule](#removing-the-udev-rule).

## One-time setup: device access

OpenGHub needs read/write access to your Logitech devices (`/dev/hidraw*`) and to `/dev/uinput` (racing-wheel force feedback, gamepad mode and the virtual keyboard for remaps and macros). A small udev rule, [`packaging/70-openghub.rules`](packaging/70-openghub.rules), gives that access to the person logged in at the computer. No other users get it.

| Install | What you do |
| --- | --- |
| Arch (`openghub-local` or `openghub-bin`), `.deb`, `.rpm` | Nothing: the package installs the rule and reloads udev. Just replug. |
| Flatpak, AppImage, `npm run tauri dev` | Click **Install** when the app asks (or *Install device access* on the Devices page). Then replug. |

**Always:** unplug and plug back in your device or its USB receiver once after the rule is installed. Wireless devices also need to be awake: move the mouse or press a key.

**You do not need to join any group** (`input`, `plugdev`, …). The rule uses systemd's `uaccess` tag instead.

**Installing the rule by hand.** Do this only if the in-app button does not work (for example, no polkit on your system). From a copy of this repository:

```sh
sudo cp packaging/70-openghub.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules
sudo udevadm trigger --action=add --subsystem-match=hidraw
sudo udevadm trigger --action=add --subsystem-match=misc --attr-match=name=uinput
# then unplug and reconnect the device (or its receiver)
```

Without a copy of the repository, download the rule first:

```sh
curl -fsSL -o /tmp/70-openghub.rules https://raw.githubusercontent.com/helyx7/Logitech-G-Hub-linux-/master/packaging/70-openghub.rules
sudo cp /tmp/70-openghub.rules /etc/udev/rules.d/
```

Then run the three `udevadm` lines above and replug.

Keep the file name **`70-`**openghub.rules. A `99-` name does not work: it runs after systemd's `73-seat-late.rules`, which is what actually grants the access. [docs/permissions.md](docs/permissions.md) explains why.

**Check it worked**

```sh
ls -l /dev/hidraw* /dev/uinput
```

A `+` at the end of the permissions (for example `crw-rw----+`) means your user has access.

### Removing the udev rule

Packages remove their own rule when you uninstall them. A rule installed by the app or by hand lives in `/etc/udev/rules.d/`:

```sh
sudo rm /etc/udev/rules.d/70-openghub.rules
sudo udevadm control --reload-rules
```

## Clean the build cache

`logitech update` keeps Rust's build output in `~/.cache/openghub-target` (or `$XDG_CACHE_HOME/openghub-target`). Because of that, updates rebuild only what changed. It also uses a faster build setting (thin LTO) and skips the test build.

To force a full, cold rebuild, delete the cache and build again:

```sh
rm -rf ~/.cache/openghub-target
cd ~/work/Logitech-G-Hub-linux-/packaging/arch-source
makepkg -sif --nocheck
git checkout -- PKGBUILD
```

Running `makepkg` directly is needed here: `logitech update` stops early when the installed version is already the newest. `-f` rebuilds even if a package file exists. The last line undoes the version number `makepkg` writes into the `PKGBUILD`, so the next `logitech update` does not stop on "uncommitted changes".

The cache can grow to a few GB. Deleting it is always safe; the next build is just slower.

For a non-Arch source build, the build output is in `src-tauri/target` instead: `rm -rf ~/work/Logitech-G-Hub-linux-/src-tauri/target`.

## Background daemon

OpenGHub can also run headless, as a systemd **user** service. It scans your devices at
login, writes settings and lighting to them, and keeps working with no window open —
across closing the app and across reboots.

```sh
logitech daemon status      # is it running? (default action)
logitech daemon enable      # start it now and at every login
logitech daemon disable     # stop it and remove it from login
logitech daemon start       # start without enabling
logitech daemon stop        # stop without disabling
logitech daemon restart
```

`logitech daemon` wraps `systemctl --user … openghub-daemon.service`. The unit lives in
[`packaging/openghub-daemon.service`](packaging/openghub-daemon.service) and is installed
by the Arch package to `/usr/lib/systemd/user/`: it waits for the desktop session and
Bluetooth, restarts on failure, and runs `openghub --daemon` — the same app without a
window. Read its log with `journalctl --user -u openghub-daemon`.

## Troubleshooting

**No devices, or only demo devices.** Unplug and replug the device or its receiver. Wake wireless devices. Then check access with `ls -l /dev/hidraw*` (see [Check it worked](#one-time-setup-device-access)). Quit Solaar, Piper and `ratbagd` (`systemctl stop ratbagd`): they talk to the same device and get in the way.

**Permission denied, or no `+` on `/dev/hidraw*`.** The rule is missing, misnamed or not loaded. Look for it:

```sh
ls /etc/udev/rules.d/ /usr/lib/udev/rules.d/ | grep openghub
```

You should see `70-openghub.rules`. If you see `99-openghub.rules`, delete it (`sudo rm /etc/udev/rules.d/99-openghub.rules`) and install the `70-` rule. Then run the `udevadm` lines from [Installing the rule by hand](#one-time-setup-device-access) and replug.

**Racing wheel has no force feedback, or remaps do nothing.** Check `ls -l /dev/uinput` shows a `+`. If `/dev/uinput` does not exist, load the module with `sudo modprobe uinput`, then run the `udevadm` lines again.

**Flatpak: "Install" does nothing, or Games / LIGHTSYNC effects fail.** The Flatpak runs these helpers on the host through `flatpak-spawn --host`. That needs the `org.freedesktop.Flatpak` permission, which the app has by default. If you changed its permissions (for example in Flatseal), reset them:

```sh
flatpak override --user --reset io.github.slyvan25.OpenGHub
```

The "Install" button also needs `pkexec` (polkit) on the host. Without it, [install the rule by hand](#one-time-setup-device-access).

**AppImage opens a black window.** Use the newest release AppImage; [docs/permissions.md](docs/permissions.md#appimage) explains the cause.

**The app won't open.** Run it from a terminal (`logitech --wait`, `openghub`, or `flatpak run io.github.slyvan25.OpenGHub`) and read the error. Include it when you ask for help.

More help: [beginner guide → Troubleshooting](docs/GUIDE.md#8-troubleshooting) and [docs/permissions.md](docs/permissions.md).

## What you get

- **Devices** — every HID++ 2.0 device is discovered automatically, wired, over Bluetooth or behind a LIGHTSPEED / Unifying / Bolt receiver, with its battery, firmware and the exact renders and button/zone geometry G HUB uses (fetched from Logitech's public CDN at runtime, never bundled).
- **Sensitivity** — DPI stages, default and shift stage, polling rate up to 8 kHz.
- **Assignments** — drag commands, keys, system actions or macros onto any button with front/side mouse callouts and direct MX Keys S top-row keycap mapping, G-Shift as a second layer, and a guard that never leaves you without a primary click. Applied live (`0x8110` / `0x1B04`) and written to the device's on-board memory so they survive without the app.
- **Backlight & Power** — dedicated MX Keys S workspace (`0x1982`) with brightness, mode selector, 15-min default backlight timeout, keep-awake timer to prevent 5-min sleep, and Fn-Lock (`0x40A3`).
- **Scroll & Haptics** — MX Master 4 SmartShift (`0x2111`) ratchet/free-spin mode and threshold, Hi-Res smooth scrolling (`0x2121`), thumb wheel inversion (`0x2150`), and Haptic Sense feedback (`0x19B0`).
- **Macros** — G HUB's three-step editor, written to on-board memory with a backup first.
- **LIGHTSYNC** — per-zone fixed / breathing / colour cycle on the device, plus a screen sampler and an audio visualizer streamed from the app.
- **Profiles** — per game, switched automatically when the game runs; rename, duplicate, disable; import your existing G HUB `settings.db`; share and install community profiles.
- **Games** — a launcher that finds Steam, Heroic (Epic / GOG) and Lutris libraries.
- **Racing wheels** — G923 and its relatives: operating range, centering spring, sensitivity, pedal curves, RPM LEDs, centre calibration, and a userspace force-feedback driver so games get real FFB. TrueForce works under Proton. A *gamepad mode* makes the wheel show up as an Xbox controller for games without wheel support (Rocket League, say).
- **Lua scripting** — G HUB's scripting API (`OnEvent`, `PressKey`, `OutputLogMessage`, …) per profile; scripts written for G HUB run unchanged.
- **Firmware** — release notes and version checks from Logitech's own firmware packages, and updates over the standard HID++ DFU sequence.
- **Fast startup** — the device scan finishes in under 0.5 s and the window opens from cache while the scan runs.
- **Background daemon** — run headless as a systemd user service so devices stay configured across closing the app and reboots (see [Background daemon](#background-daemon)).
- **Everything else** — tray menu, launch at startup, start minimised, low-battery mode, sleep timers, left-handed layout, on-board memory mode.

## Tested hardware

Developed against:

- **G502 LIGHTSPEED** — mouse features, on-board memory, lighting, macros, scripting.
- **G502 X PLUS** (`0x4099`) — front and side renders, and on-board memory flash-sync when the app exits.
- **MX Master 4** (`0xB042`, Logi Bolt receiver / Bluetooth) — SmartShift, Hi-Res scroll and thumb wheel, haptics, Easy-Switch between hosts, remappable controls (`0x1B04`), front and side renders.
- **MX Keys S** (`0xB378`, Bluetooth) — backlight with its 15-minute auto-off timeout (kept alive by the app or background daemon), Fn-lock, Easy-Switch, remappable controls (`0x1B04`).
- **G923 Racing Wheel** — PS4/PC edition: force feedback, TrueForce, shifter, pedals, gamepad mode.

Any other HID++ 2.0 device should work for the features it exposes — the app reads the device's own feature list and adapts. If yours doesn't, open an issue with the output of *Device settings → HID++ features*.

## Games and Proton

Native games and anything through SDL see OpenGHub's virtual wheel with full force feedback. Proton routes Logitech wheels over hidraw by default (that is what lets TrueForce reach the wheel); to give a Proton game the driver's wheel *and* keep TrueForce, launch it with `PROTON_DISABLE_HIDRAW=0x046d/0xc266 %command%`. The [wheel notes](docs/wheels.md) explain the trade-offs.

## Where things live

| | Path |
| --- | --- |
| Configuration (profiles, settings) | `~/.config/openghub/config.json` |
| Device renders, layouts, firmware packages, backups | `~/.local/share/openghub/` |
| udev rule | `/usr/lib/udev/rules.d/70-openghub.rules` (installed by a package) or `/etc/udev/rules.d/70-openghub.rules` (installed from the app or by hand) |
| Launch at startup | `~/.config/autostart/openghub.desktop` |
| Background daemon unit | `/usr/lib/systemd/user/openghub-daemon.service` (installed by the Arch package) |

## Developing

```sh
npm install
npm run tauri dev            # against your hardware
npm run dev                  # browser only, against the mock backend
npm run tauri build          # .deb, .rpm and AppImage in src-tauri/target/release/bundle
```

Build tools are the same as in [Build this copy from source](#build-this-copy-from-source-debian-ubuntu-fedora) (Arch: `git base-devel rust nodejs npm`). Plain `cargo build` makes a dev binary that expects the Vite dev server, so use `npm run tauri ...`. Tests: `cargo test --lib` in `src-tauri`, `npm run check` for the frontend. More in [docs/development.md](docs/development.md).

## Documentation

- [Device permissions and startup](docs/permissions.md)
- [HID++ and the device layer](docs/hidpp.md) — protocol, on-board memory, remapping, G-Shift, device settings, firmware
- [Racing wheels](docs/wheels.md) — the classic command channel, the FFB driver, pedals, TrueForce, Proton
- [Lighting and artwork](docs/lighting.md) — zones, software effects, where the renders come from
- [Profiles, games and scripting](docs/profiles.md) — per-game profiles, community profiles, G HUB import, Lua
- [Developing](docs/development.md)
- [Publishing on Flathub](docs/flathub.md)

## Contributing

Issues and pull requests are welcome. Community profiles live in a separate repository, [openghub-community](https://github.com/Slyvan25/openghub-community), one JSON file per profile under a CC0 licence; the app's *Share…* menu exports the file for you.

Please don't contribute Logitech's own files (artwork, firmware, databases): the app fetches what it needs from Logitech's public CDN at runtime, and the repository stays clean.

## Trademarks and licence

OpenGHub is not affiliated with or endorsed by Logitech. G HUB, LIGHTSPEED, LIGHTSYNC and TrueForce are trademarks of Logitech.

Released under the [MIT licence](LICENSE).
