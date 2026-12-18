# AGENTS.md

Guidance for coding agents working in this repository.

## Project

A Rust rewrite of the C++/Qt `radeon-profile` GUI and its root daemon `radeon-profile-daemon`,
for monitoring and controlling AMD GPUs on Linux. See [README.md](./README.md) for the goals.

The project is in early development: the workspace below is the target layout, and parts of it
may not exist yet. Create crates as they are needed, following this layout.

## Layout

```
Cargo.toml          workspace
crates/protocol     GUI <-> daemon messages and framing (shared by both sides)
crates/core         card detection, sysfs/hwmon reading and writing, fan curves
crates/daemon       radeon-profile-daemon binary (runs as root)
crates/gui          radeon-profile binary (egui window, plus a command-line front-end)
dist/               systemd unit, .desktop file, icons
```

## Reference implementation

The C++ code is the specification for behaviour. When porting a feature, read the matching
code first:

* GUI: https://github.com/MaesterZ/radeon-profile (`radeon-profile/`)
  * `dxorg.cpp`, `globalStuff.h`: sysfs and hwmon paths, power profiles, fan, power cap
  * `ioctl_amdgpu.cpp`, `ioctl_radeon.cpp`, `ioctlHandler.h`: DRM ioctls
  * `gpu.cpp`: card detection, display info, GLX info
  * `settings.cpp`: options and their defaults. The Rust version does not read or write the
    C++ configuration files (INI + XML): its settings are in its own TOML file
  * `tab_*.cpp`, `dialogs/`, `components/`: UI behaviour
* Daemon: https://github.com/MaesterZ/radeon-profile-daemon (`rpdthread.cpp`)

Do not copy known bugs. For example, `amdgpuIoctlHandler::getGpuUsage` passes `&tmp` and never
fills its output, and the daemon's path check (`startsWith("/sys/class/drm/")`) accepts `..`.

## Commands

```bash
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

Run `fmt`, `clippy` and the tests before considering a change done.

## Rules

### Daemon (security sensitive)

The daemon runs as root and its socket is open to local users. Treat every message as hostile.

* Only write to an explicit allowlist of attribute names (`pwm1`, `pwm1_enable`,
  `power_dpm_force_performance_level`, `pp_power_profile_mode`, `power1_cap`, ...) under a
  real AMD card's device or hwmon directory. Resolve the real path (`canonicalize`) before
  checking it. Never accept a path prefix check alone.
* Validate values (numeric ranges, known keywords) before writing.
* Never create or copy files in `/tmp` or other shared directories.
* Keep the watchdog: when the client disconnects or stops answering, set `pwm1_enable` back to
  automatic (`2`).
* Keep dependencies minimal. No GUI dependencies in the daemon or `protocol` crates.

### Protocol

* Defined only in `crates/protocol`; the GUI and the daemon never build messages by hand.
* Every message is framed (length-prefixed). Never rely on one read being one message.
* Version the protocol so that a mismatched GUI and daemon fail with a clear error.

### Core

* Reading must work as a normal user, without the daemon.
* Only the `amdgpu` driver is supported. Read everything from sysfs and hwmon: no DRM ioctls,
  no debugfs. Add an ioctl only for a value sysfs does not provide.
* Read `/sys` and `/proc` directly instead of running external commands.
* Every feature is optional: a missing sysfs file disables that feature, it is not an error.
* Make the sysfs root configurable so tests can run against a fake directory tree, without a
  GPU.

### Code style

* Stable Rust, edition 2024, no `unsafe` (the workspace forbids it).
* Errors: `thiserror` in libraries, `anyhow` in binaries. No `unwrap()` on I/O or parsed input.
* Logging with `log` (or `tracing`), not `println!`.

## Changelog

Record user-visible changes in [CHANGELOG.md](./CHANGELOG.md), newest first, under a
`# [YYYY-MM-DD]` heading. Explain what changed and why, in prose, as in the existing entries.

## Commits

Small, focused commits with an imperative subject line (e.g. `Add hwmon fan speed reading`).
