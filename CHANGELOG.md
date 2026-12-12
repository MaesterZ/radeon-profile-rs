# [2026-12-12]

## First working core, daemon and command-line front-end

The workspace now has its four crates. The GUI does not exist yet: `radeon-profile` is a
command-line front-end (`status`, `watch`, `fan`, `power-level`, `power-profile`, `power-cap`)
used to test the rest on real hardware.

The design is much simpler than the C++ version. Only the `amdgpu` driver is supported, and
every value is read from sysfs and hwmon (clocks, voltage, temperatures, fan, load, VRAM, power,
power level, power profiles, DPM tables). The DRM ioctls, the debugfs `amdgpu_pm_info` file, the
shared memory between the GUI and the daemon, the copy of that file in `/tmp`, and the calls to
`lspci`, `modinfo` and `sensors` are gone. The card name comes from the PCI ID database
(`pci.ids`). The code has no `unsafe` block.

The daemon no longer accepts file paths. The client names a card (`card1`) and a setting, and
the daemon writes only `pwm1`, `pwm1_enable`, `power_dpm_force_performance_level`,
`pp_power_profile_mode` or `power1_cap` in that card's own directories, after resolving the real
path and checking the value (PWM up to `pwm1_max`, power cap within `power1_cap_min..max`, an
existing non-`CUSTOM` power profile, a known power level). The C++ daemon checked only a path
prefix, which accepted `..`.

The protocol is length-prefixed text with a version check, so a mismatched GUI and daemon fail
with a clear message. The socket moved to `/run/radeon-profile/daemon.sock`. The watchdog is
kept: when a client disconnects or sends nothing for 20 seconds, the fans it switched to manual
go back to automatic control. Fan curves keep the default curve and the hysteresis of the C++
version; the first reading now applies the curve at once, where the C++ version waited for the
temperature to change.

The systemd unit is in `dist/`. It drops `ProtectKernelTunables`, which made `/sys` read-only and
would block fan and power control, and adds `PrivateTmp` since `/tmp` is no longer shared.

# [2026-12-08]

## Start of the Rust rewrite

New repository for a Rust rewrite of
[`radeon-profile`](https://github.com/MaesterZ/radeon-profile) and
[`radeon-profile-daemon`](https://github.com/MaesterZ/radeon-profile-daemon). The GUI and the
daemon now live in one repository, so the protocol between them can be defined once and
changed in a single commit.

Added the README (goals and planned architecture), contributor guidance for coding agents
(`AGENTS.md`), the license (GPL-2.0, unchanged from the original project) and `NOTICE.md`
(copyright, attribution to the original authors, third-party assets and trademarks).
