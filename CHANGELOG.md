# [2026-12-18]

## Settings saved in a TOML file

Settings are now saved in `~/.config/radeon-profile/settings.toml` instead of the configuration
files of the C++ version (`radeon-profile-settings`, Qt's INI format, and
`radeon-profile-auxstuff`, XML). Until now the program edited those files in place, key by key
and element by element, so that the C++ version could keep using them. The C++ version is now
replaced, and one TOML file, grouped by topic (`[general]`, `[window]`, `[fan]`,
`[fan_profiles]`, `[launch]`, `[[launch_profiles]]`, `[events.<name>]`), is easier to read and
to edit by hand.

Nothing is lost on the way: when `settings.toml` does not exist, the settings are imported once
from the files of the C++ version (fan profiles, launch profiles, events and options), and the
first save writes them to the TOML file. The files of the C++ version are never modified, so
going back to it still works with the settings it had. Its plots and the options this version
does not use are not carried over.

A typo in a hand-edited file only loses that value, which keeps its default, with a warning in
the log; an invalid fan profile, launch profile or event is skipped. A file that cannot be read
at all (a syntax error, or a newer format) is renamed to `settings.toml.bak` before the next
save instead of being overwritten.

# [2026-12-16]

## What the power profiles do

In the Power tab, hovering a power profile now explains it: BOOTUP_DEFAULT, 3D_FULL_SCREEN,
WINDOW_3D (newer cards), POWER_SAVING, VIDEO, VR and COMPUTE. The profiles come from the power
management firmware of the card (the SMU), through the kernel driver: they change how eagerly the
firmware raises the clocks, not the highest clocks. CUSTOM stays greyed out, with the tooltip
"Not available (no overclocking)": it needs tuning values written along with it, which this
program does not do.

## Steady clock levels in the Info tab

The GPU row of "Clock levels" flickered between "0 MHz" and "500 MHz" at idle. The kernel's list
of levels changes with the state of the card: while the graphics engine sleeps (GFXOFF), an RX
6500 XT lists a sleep level `S: 0Mhz` before its real levels, and between its lowest and highest
clock it lists the current clock as an extra level. The tab drew the list as read, so the row
changed several times a second.

The tab now keeps every level it has seen, so the row stays the same: `0 MHz  500 MHz  2975 MHz`
on an RX 6500 XT, with the current one highlighted, `0 MHz` while the engine sleeps. The sleep
level is listed by the kernel only while the card sleeps, so it appears the first time the card
goes to sleep and then stays. A clock between two levels is not a level: it is shown in a new
"now" column, which also says "asleep". Cards with fixed levels (such as Polaris) still show all
of theirs: an active level between two others counts once it has also been seen inactive.

The tab used to read the levels at every frame, which means on every mouse move. It now reads
them every 3 seconds, set by the new `clockLevelsInterval` key of the settings file (in seconds;
the C++ version ignores it). At idle the GPU still switches between sleep and its lowest level
several times a second, so the highlight shows one sample per interval.

## System tray icon

The window now has an icon in the system tray (KDE, GNOME with the AppIndicator extension, which
Ubuntu enables, and other desktops that support StatusNotifierItem). Its tooltip shows the
temperature, GPU clock and load, fan speed, power and the active event. A left click opens or
hides the window. The right-click menu switches the fan mode (automatic, fixed speed or the
selected curve) and the power level (auto, low, high), toggles "Close window to tray" and "Start
minimized", and quits.

With "Close window to tray", closing the window keeps the program running in the tray:
monitoring, the fan curve, events and launched programs carry on, and the daemon keeps the fan
under the program's control. With "Start minimized", the program starts in the tray. Both are
the `closeToTray` and `startMinimized` keys of the C++ settings, off by default as in the C++
version. Quitting from the tray while launched programs run asks first, as closing the window
does.

When the tray icon is shown, the window is drawn through X11 (XWayland on a Wayland desktop).
The window library destroys a closed window only when the window opens again, and a Wayland
window cannot be hidden in the meantime, so a window closed to the tray would stay on screen.
With GNOME's `xwayland-native-scaling`, the window stays sharp with fractional scaling. Without
a tray, nothing changes: the window uses Wayland and closing it quits.

"Minimize to tray" (`minimizeToTray`) is not supported: the window library does not report that
a window was minimized. The setting is kept in the file for the C++ version.

The tray uses `ksni`, a pure-Rust implementation over D-Bus, in the GUI only.

# [2026-12-15]

## Events

The window gets an Events tab, as in the C++ version. An event starts when the temperature
goes above a threshold or when a given binary runs, and changes the power profile, the power
level or the fan (automatic, a fixed speed, or a fan profile). When its condition ends, the
power profile, power level and fan are restored to what they were before. Only one event is
active at a time, the first enabled one by name, and a temperature event ends one degree below
its threshold so that it does not switch on and off around it. Events are checked at every
refresh, also when the window is hidden, once "Check events" is ticked; like the other
settings, changes go through the daemon.

Events are read from and saved to the files of the C++ version (the `RPEvents` element and the
`eventsTracking` key), in the same format, so both versions share them. Attributes this
version does not know are written back unchanged.

A few things differ from the C++ version. Running binaries are found by reading `/proc`
instead of running `pidof`, with the same matching rules (a name or a full path). Only what
the event changed is restored when it ends. Reverting an event by hand no longer starts it
again at the next refresh: it waits until its condition has ended. Disabling, renaming or
removing the active event ends it, and two events can no longer have the same name (the C++
version kept a copy when an event was renamed). There is no file chooser for the binary yet:
type its name or path.

## Launch profiles

The window gets a Launch tab, the "Exec" tab of the C++ version: profiles that start a program
with its arguments and a set of environment variables, such as `GALLIUM_HUD=fps` or
`vblank_mode=0`. The editor lists the environment variables the C++ version knows, by group,
with their possible values, and any other variable can be added by hand. Profiles are read from
and saved to the files of the C++ version, so existing profiles carry over and both versions
keep reading them, along with the "append system environment" and double-click options.

Programs are started directly, as the user running the window: no shell and no daemon. The
arguments are split the way the C++ version split them (double quotes group words), so `$`,
`*` or `;` reach the program as they are. Their output is shown in the tab, can be saved to
`~/.local/share/radeon-profile/`, and a running program can be stopped. When the profile has a
GPU log file, the clocks, voltage and temperature are written to it at every refresh while the
program runs, in the format of the C++ version; a name without a directory goes to the same
data directory. Closing the window while programs still run asks before stopping them.

A few things work differently from the C++ version. Editing a profile and changing its name
renames it instead of adding a copy, and two profiles can no longer have the same name.
Environment values with spaces are quoted, so they reach the program whole. A program given by
name is looked up in `PATH`, not only in `/usr/bin`. The GPU log is written line by line
instead of when the program exits, so it survives a crash.

## GPU voltage while the graphics engine is off

Recent cards (such as the RX 6500 XT) power off their graphics engine between frames when
idle (GFXOFF). The voltage sensor then reads a few millivolts, so the window showed a minimum
GPU voltage of 6 mV. A reading below 100 mV is now taken as "engine off": it is left out of the
minimum, maximum and average, the window shows "off" as the current voltage, and
`radeon-profile watch` prints "GPU off". The current value in the window now always comes from
the last reading; it used to repeat the last value that was available.

# [2026-12-14]

## Info tab and desktop entry

The window gets an Info tab: the card details (PCI, VBIOS, VRAM, PCIe link and levels), the
clock levels with the active one highlighted, and the display connectors with the monitors
plugged into them, read from their EDID. The window now has the application icon, and
`dist/` has a desktop entry (`radeon-profile.desktop`) and the icon of the C++ version.

## Fan and power controls in the window

The window gets Fan and Power tabs, which go through the daemon like the command-line front-end.

The Fan tab sets the fan to automatic, a fixed speed, or a curve. The curve editor shows the
selected profile with the current temperature: drag a point to move it, double-click to add
one, right-click to remove one. Profiles can be saved, saved under a new name, reverted and
deleted (except `default`), and the hysteresis changed. Changes are saved to the files of the
C++ version, touching only the fan profiles and those two keys, so both versions keep reading
them.

The Power tab sets the power level, the power profile (`CUSTOM` is not supported) and the
power cap, within the limits of the card.

Reading the card and driving the fan now run in a background thread instead of the drawing
loop, so the fan curve keeps running when the window is hidden or minimised and the compositor
stops giving it frames. Closing the window gives fan control back to the firmware, as the
command-line front-end does; the power level, profile and cap stay as set.

## First window

`radeon-profile` without a command now opens a window, built with egui: the card name and
details (PCI slot, VRAM, PCIe link, VBIOS, power level) at the top, the current, minimum and
maximum of every value on the left, and graphs of the temperatures, clocks, loads and power
over the last 10 minutes, refreshed at the interval saved in the settings. The status that
`radeon-profile` printed before is now `radeon-profile status`.

egui was chosen over GTK4 and Qt because the graphs and the fan curve editor, the core of the
application, are simple to draw with it, it builds with Cargo alone, and it runs on Wayland and
X11. It does not follow the desktop theme. The daemon does not depend on it.

## Reading history

The core crate keeps the readings of the last 10 minutes (the default time range of the C++
graphs) and the minimum, average and maximum of each value since the start. The graphs of the
GUI will be drawn from it. `radeon-profile record SECONDS` reads the card for a while and prints
those statistics.

## Clear message when the daemon drops the client

When the daemon closes the connection, for example after 20 seconds without a message, the
client used to stop with a bare `Broken pipe` error. It now says that the daemon closed the
connection and gave fan control back to the firmware. Tested on an RX 6500 XT with the Rust
daemon installed: fixed speed, the saved fan curve, and the watchdog on a frozen client.

## Connected displays and more card details

`radeon-profile displays` lists the card's display connectors, whether a monitor is plugged in
and enabled, its DPMS state and its resolutions. For each monitor, the EDID gives the
manufacturer (named through `pnp.ids`, as in the C++ version), model, native mode and refresh
rate, size and year. The C++ version asked the X server through Xrandr; reading sysfs works on
Wayland and without a display server. Writeback connectors are left out, and an EDID with a
bad header or checksum is ignored.

`radeon-profile status` now also shows the PCIe link, the PCIe DPM levels, the VBIOS version,
the VRAM size and vendor, and the fabric, SoC and display clock levels. The current readings
add the memory controller load and the GTT (system memory used by the GPU). Cards with an
internal PCIe switch, such as Navi 24, report the switch link (x16) in `current_link_width`;
the PCIe levels show the real link to the motherboard (x4 on an RX 6500 XT).

## Fan profiles and settings of the C++ version

The command-line front-end now reads the configuration of the C++ version from
`~/.config/radeon-profile/` (or `$XDG_CONFIG_HOME`), and from the legacy
`~/.radeon-profile-settings` and `~/.radeon-profile-auxstuff` files when the new ones do not
exist, as the C++ code does. Saved fan curves carry over: `radeon-profile fan profiles` lists
them, and `radeon-profile fan curve [PROFILE]` follows the selected profile (or the one named)
with the saved hysteresis. `watch` uses the saved refresh interval. The files are only read,
never written.

The hysteresis is no longer a command-line argument: it comes from the settings, and is 0 °C
when none is saved, the default of the C++ version (the previous default here was 2 °C).

Invalid fan steps (not a number, above 100 °C or 100 %) are skipped with a warning; the C++
version read a step that was not a number as 0. A malformed file falls back to the defaults
instead of stopping the program. Reading the XML file adds `roxmltree`, a small parser without
dependencies, behind the `settings` feature of the core crate so the daemon does not use it.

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
