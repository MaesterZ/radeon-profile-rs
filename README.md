# AMD Radeon Profile (Rust)

Monitor and control AMD Radeon GPUs on Linux: clocks, temperatures, fan curves and power
profiles.

This is a Rust rewrite of [`radeon-profile`](https://github.com/MaesterZ/radeon-profile) and
[`radeon-profile-daemon`](https://github.com/MaesterZ/radeon-profile-daemon), combined in one
repository.

> **Status: early development.** The window monitors the card and controls the fan (automatic,
> fixed speed, or a curve with an editor), the power level, the power profile and the power
> cap, through the daemon, runs events, starts programs from launch profiles, and can keep
> running in the system tray. Overclocking is not there yet.

# Goals

* **Same features** as the C++ version: monitoring of GPU parameters (frequencies, voltages,
  usage, temperature, fan speed, VRAM, power), DPM profiles and power levels, fan control with
  custom curves or fixed speed, events (e.g. change the fan profile above a temperature, or
  force DPM to high when a given binary runs), and launching binaries with sets of environment
  variables.
* **Monitoring works without the daemon.** Reading the GPU needs no root: everything comes from
  sysfs and hwmon files that everyone can read. No ioctls, no debugfs. Only changing settings
  (fan, power level, power profile, power cap) needs the daemon.
* **A small, strict daemon.** It runs as root, so it only writes values to an allowlist of
  sysfs attributes, after resolving the real path. It still resets the fan to automatic
  control when the GUI stops responding.
* **One protocol shared by the GUI and the daemon**, defined in a single crate. The Qt-specific
  shared memory and `QDataStream` messages are gone.
* **No Qt and no X11.** Display information is read from sysfs (`/sys/class/drm/card*-*/edid`)
  instead of Xrandr, so it works on Wayland too.
* **Fewer external tools.** Data is read from `/sys` and `/proc` instead of calling `ls`,
  `lspci`, `sensors`, `modinfo`, `pidof` or `whoami`. `glxinfo` is still optional, for the
  OpenGL information tab.
* **Existing settings are kept.** Settings live in one TOML file,
  `~/.config/radeon-profile/settings.toml`. The first time, they are imported from the
  configuration files of the C++ version in the same directory, so fan curves, launch
  profiles and events carry over. Those files are never modified.

# Architecture

A Cargo workspace:

| Crate | Role |
| --- | --- |
| `crates/protocol` | Messages between the GUI and the daemon, and their framing |
| `crates/core` | Card detection, sysfs/hwmon reading and writing, fan curves |
| `crates/daemon` | `radeon-profile-daemon`, the root systemd service |
| `crates/gui` | `radeon-profile`, the desktop application (egui) and its command-line front-end |

The binaries keep their C++ names, so the systemd unit and desktop entry stay the same.

# Supported hardware

AMD GPUs using the `amdgpu` kernel driver, tested on a Radeon RX 6500 XT (Navi 24). The legacy
`radeon` driver (cards before GCN) is not supported.

# Build

Requires a recent stable Rust toolchain ([rustup](https://rustup.rs/)).

```bash
cargo build --release
```

# Try it

Monitoring, as a normal user:

```bash
./target/release/radeon-profile            # opens the window
./target/release/radeon-profile status
./target/release/radeon-profile watch
./target/release/radeon-profile displays
```

Changing settings needs the daemon:

```bash
sudo install -m 755 target/release/radeon-profile-daemon /usr/local/bin/
sudo install -m 644 dist/radeon-profile-daemon.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now radeon-profile-daemon

# Optional: application menu entry
sudo install -m 755 target/release/radeon-profile /usr/local/bin/
sudo install -m 644 dist/radeon-profile.desktop /usr/local/share/applications/
sudo install -m 644 dist/radeon-profile.png /usr/local/share/icons/hicolor/512x512/apps/

./target/release/radeon-profile fan fixed 50      # until Ctrl-C
./target/release/radeon-profile fan profiles      # saved fan profiles
./target/release/radeon-profile fan curve         # selected profile, until Ctrl-C
./target/release/radeon-profile power-level auto
./target/release/radeon-profile power-profile 1
./target/release/radeon-profile power-cap 80
```

The daemon gives fan control back to the firmware when the client exits or stops answering
for 20 seconds. Run `radeon-profile --help` for all commands.

# Credits

* [marazmista](https://github.com/marazmista), author of the original
  [radeon-profile](https://github.com/marazmista/radeon-profile) and
  [radeon-profile-daemon](https://github.com/marazmista/radeon-profile-daemon)
* Icons: http://proicons.deviantart.com/art/Graphics-Cards-Icons-H1-Pack-161178339

# License

[GPL-2.0](./LICENSE.md), like the original project. See [NOTICE.md](./NOTICE.md) for copyright and attribution.
