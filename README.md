# AMD Radeon Profile (Rust)

Monitor and control AMD Radeon GPUs on Linux: clocks, temperatures, fan curves and power
profiles.

This is a Rust rewrite of [`radeon-profile`](https://github.com/MaesterZ/radeon-profile) and
[`radeon-profile-daemon`](https://github.com/MaesterZ/radeon-profile-daemon), combined in one
repository.

> **Status: early development.** Nothing is usable yet. Until this project reaches feature
> parity, use the C++ version.

# Goals

* **Same features** as the C++ version: monitoring of GPU parameters (frequencies, voltages,
  usage, temperature, fan speed, VRAM, power), DPM profiles and power levels, fan control with
  custom curves or fixed speed, events (e.g. change the fan profile above a temperature, or
  force DPM to high when a given binary runs), and launching binaries with sets of environment
  variables.
* **Monitoring works without the daemon.** Reading the GPU needs no root: ioctls go through the
  render node (`/dev/dri/renderD*`) and the sysfs and hwmon files can be read by everyone. Only
  changing settings (fan, power level, power profile, power cap) needs the daemon or root.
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
* **Existing settings are kept.** The configuration files of the C++ version
  (`~/.config/radeon-profile/`) are read, so fan curves, plots and events carry over.

# Architecture (planned)

A Cargo workspace:

| Crate | Role |
| --- | --- |
| `crates/protocol` | Messages between the GUI and the daemon, and their framing |
| `crates/core` | Card detection, sysfs/hwmon reading, DRM ioctls, settings |
| `crates/daemon` | `radeon-profile-daemon`, the root systemd service |
| `crates/gui` | `radeon-profile`, the desktop application |

The binaries keep their C++ names, so the systemd unit and desktop entry stay the same.

# Supported hardware

AMD GPUs using the `amdgpu` kernel driver. Support for the legacy `radeon` driver (cards before
GCN) is not decided yet.

# Build

Requires a recent stable Rust toolchain ([rustup](https://rustup.rs/)).

```bash
cargo build --release
```

# Credits

* [marazmista](https://github.com/marazmista), author of the original
  [radeon-profile](https://github.com/marazmista/radeon-profile) and
  [radeon-profile-daemon](https://github.com/marazmista/radeon-profile-daemon)
* Icons: http://proicons.deviantart.com/art/Graphics-Cards-Icons-H1-Pack-161178339

# License

[GPL-2.0](./LICENSE.md), like the original project. See [NOTICE.md](./NOTICE.md) for copyright and attribution.
