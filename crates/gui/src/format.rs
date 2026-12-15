//! Text output of the command-line front-end.

use std::fmt::Write;

use radeon_profile_core::fan::FanCurve;
use radeon_profile_core::history::{History, Metric};
use radeon_profile_core::settings::Settings;
use radeon_profile_core::{
    Card, Connector, ConnectorStatus, DpmLevel, FanMode, PowerLevel, Readings,
};

fn fan_mode(mode: FanMode) -> &'static str {
    match mode {
        FanMode::Manual => "manual",
        FanMode::Auto => "auto",
    }
}

/// `40°C→35%, 65°C→100%`.
pub fn fan_curve(curve: &FanCurve) -> String {
    let points: Vec<String> = curve
        .points()
        .iter()
        .map(|p| format!("{}°C→{}%", p.temp_c, p.percent))
        .collect();
    points.join(", ")
}

/// One line per fan profile; `*` marks the selected one.
pub fn fan_profiles(settings: &Settings) -> String {
    let (current, _) = settings.current_fan_profile();
    let mut out = String::new();
    for (name, curve) in &settings.fan_profiles {
        let mark = if name == current { "*" } else { " " };
        let _ = writeln!(out, "{mark} {name}: {}", fan_curve(curve));
    }
    let _ = writeln!(
        out,
        "Hysteresis when cooling down: {}°C",
        settings.temperature_hysteresis_c
    );
    out
}

/// One line with every available value.
pub fn readings_line(r: &Readings) -> String {
    let mut parts = Vec::new();
    if let Some(v) = r.gpu_clock_mhz {
        parts.push(format!("GPU {v} MHz"));
    }
    if let Some(v) = r.mem_clock_mhz {
        parts.push(format!("MEM {v} MHz"));
    }
    if r.gfx_off {
        parts.push("GPU off".to_owned());
    } else if let Some(v) = r.gpu_voltage_mv {
        parts.push(format!("{v} mV"));
    }
    if let Some(v) = r.gpu_busy_percent {
        parts.push(format!("load {v}%"));
    }
    if let Some(v) = r.mem_busy_percent {
        parts.push(format!("mem load {v}%"));
    }
    for (name, value) in [
        ("edge", r.temp_edge_c),
        ("junction", r.temp_junction_c),
        ("mem", r.temp_mem_c),
    ] {
        if let Some(v) = value {
            parts.push(format!("{name} {v:.0}°C"));
        }
    }
    let mut fan = Vec::new();
    if let Some(v) = r.fan_rpm {
        fan.push(format!("{v} RPM"));
    }
    if let Some(v) = r.fan_percent {
        fan.push(format!("{v:.0}%"));
    }
    if let Some(mode) = r.fan_mode {
        fan.push(fan_mode(mode).to_owned());
    }
    if !fan.is_empty() {
        parts.push(format!("fan {}", fan.join(" ")));
    }
    match (r.vram_used_mib, r.vram_total_mib) {
        (Some(used), Some(total)) => parts.push(format!("VRAM {used}/{total} MiB")),
        (Some(used), None) => parts.push(format!("VRAM {used} MiB")),
        _ => {}
    }
    match (r.gtt_used_mib, r.gtt_total_mib) {
        (Some(used), Some(total)) => parts.push(format!("GTT {used}/{total} MiB")),
        (Some(used), None) => parts.push(format!("GTT {used} MiB")),
        _ => {}
    }
    match (r.power_w, r.power_cap_w) {
        (Some(power), Some(cap)) => parts.push(format!("power {power:.1}/{cap:.0} W")),
        (Some(power), None) => parts.push(format!("power {power:.1} W")),
        _ => {}
    }
    if let Some(level) = r.power_level {
        parts.push(format!("level {level}"));
    }
    if parts.is_empty() {
        "no readings available".to_owned()
    } else {
        parts.join("  ")
    }
}

/// Card description, settings and current values.
pub fn status(card: &Card) -> String {
    let mut out = String::new();
    let model = card.model().unwrap_or("unknown model");
    let _ = writeln!(out, "{}: {model}", card.name());
    if let Some(slot) = card.pci_slot() {
        let _ = writeln!(out, "  PCI slot:       {slot}");
    }
    if let Some((vendor, device)) = card.pci_id() {
        let _ = writeln!(out, "  PCI ID:         {vendor:04x}:{device:04x}");
    }
    let info = card.info();
    if let Some(link) = &info.pcie_link {
        let max = match (&link.max_speed, link.max_width) {
            (Some(speed), Some(width)) => format!(" (max {speed} x{width})"),
            _ => String::new(),
        };
        let _ = writeln!(out, "  PCIe link:      {} x{}{max}", link.speed, link.width);
    }
    let pcie = card.dpm_pcie();
    if !pcie.is_empty() {
        let levels: Vec<String> = pcie
            .iter()
            .map(|l| mark_active(format!("{}: {} x{}", l.label, l.speed, l.lanes), l.active))
            .collect();
        let _ = writeln!(out, "  PCIe levels:    {}", levels.join("  "));
    }
    if let Some(version) = &info.vbios_version {
        let _ = writeln!(out, "  VBIOS:          {version}");
    }
    match (info.vram_total_mib, &info.vram_vendor) {
        (Some(total), Some(vendor)) => {
            let _ = writeln!(out, "  VRAM:           {total} MiB ({vendor})");
        }
        (Some(total), None) => {
            let _ = writeln!(out, "  VRAM:           {total} MiB");
        }
        _ => {}
    }

    let limits = card.limits();
    if let Some(crit) = limits.temp_crit_c {
        let _ = writeln!(out, "  Critical temp:  {crit:.0}°C");
    }
    if let (Some(min), Some(max)) = (limits.power_cap_min_w, limits.power_cap_max_w) {
        let default = limits
            .power_cap_default_w
            .map(|d| format!(", default {d:.0} W"))
            .unwrap_or_default();
        let _ = writeln!(out, "  Power cap:      {min:.0}..{max:.0} W{default}");
    }
    let _ = writeln!(
        out,
        "  Fan control:    {}",
        if card.has_fan_control() {
            "available"
        } else {
            "not available"
        }
    );

    let current = card.power_level();
    if current.is_some() {
        let levels: Vec<String> = PowerLevel::ALL
            .iter()
            .map(|&l| {
                if Some(l) == current {
                    format!("[{l}]")
                } else {
                    l.to_string()
                }
            })
            .collect();
        let _ = writeln!(out, "  Power levels:   {}", levels.join(" "));
    }

    let profiles = card.power_profiles();
    if !profiles.is_empty() {
        let _ = writeln!(out, "  Power profiles:");
        for p in profiles {
            let mark = if p.active { "*" } else { " " };
            let note = if p.is_custom() {
                " (not supported)"
            } else {
                ""
            };
            let _ = writeln!(out, "    {mark} {} {}{note}", p.index, p.name);
        }
    }

    for (name, levels) in [
        ("GPU clocks", card.dpm_sclk()),
        ("Memory clocks", card.dpm_mclk()),
        ("Fabric clocks", card.dpm_fclk()),
        ("SoC clocks", card.dpm_socclk()),
        ("Display clocks", card.dpm_dcefclk()),
    ] {
        if !levels.is_empty() {
            let _ = writeln!(out, "  {:<15} {}", format!("{name}:"), dpm_levels(&levels));
        }
    }

    let _ = writeln!(out, "  Now:            {}", readings_line(&card.read()));
    out
}

fn mark_active(text: String, active: bool) -> String {
    if active { format!("[{text}]") } else { text }
}

fn dpm_levels(levels: &[DpmLevel]) -> String {
    let levels: Vec<String> = levels
        .iter()
        .map(|l| mark_active(format!("{}: {} MHz", l.label, l.mhz), l.active))
        .collect();
    levels.join("  ")
}

/// Current, minimum, average and maximum of each value read.
pub fn stats(history: &History) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{:<24} {:>9} {:>9} {:>9} {:>9}",
        "", "now", "min", "avg", "max"
    );
    let mut readings = 0;
    for metric in Metric::ALL {
        let Some(s) = history.stats(metric) else {
            continue;
        };
        readings = readings.max(s.count());
        let unit = metric.unit();
        let _ = writeln!(
            out,
            "{:<24} {:>9.1} {:>9.1} {:>9.1} {:>9.1}  {unit}",
            metric.label(),
            s.last,
            s.min,
            s.average(),
            s.max
        );
    }
    let _ = writeln!(out, "{readings} readings");
    out
}

/// The card's connectors and the monitors plugged into them.
pub fn displays(card: &Card, connectors: &[Connector]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{}: {} connectors", card.name(), connectors.len());
    for c in connectors {
        let status = match c.status {
            ConnectorStatus::Connected => "connected",
            ConnectorStatus::Disconnected => "disconnected",
            ConnectorStatus::Unknown => "unknown",
        };
        let mut details = vec![status.to_owned()];
        if c.status == ConnectorStatus::Connected {
            details.push(if c.enabled { "enabled" } else { "disabled" }.to_owned());
            if let Some(dpms) = &c.dpms {
                details.push(format!("DPMS {dpms}"));
            }
        }
        let _ = writeln!(out, "  {}: {}", c.name, details.join(", "));

        if let Some(m) = &c.monitor {
            let _ = writeln!(out, "    Monitor:      {}", m.display_name());
            if let Some(mode) = m.preferred_mode {
                let interlaced = if mode.interlaced { "i" } else { "" };
                let _ = writeln!(
                    out,
                    "    Native mode:  {}x{}{interlaced} @ {:.2} Hz",
                    mode.width, mode.height, mode.refresh_hz
                );
            }
            if let (Some((w, h)), Some(diagonal)) = (m.size_mm, m.diagonal_inches()) {
                let _ = writeln!(out, "    Size:         {w} x {h} mm ({diagonal:.1}\")");
            }
            if let Some(year) = m.year {
                let _ = writeln!(out, "    Year:         {year}");
            }
        }
        if !c.modes.is_empty() {
            let _ = writeln!(out, "    Modes:        {}", c.modes.join(" "));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fan_profile_list() {
        let settings = Settings::default();
        assert_eq!(
            fan_profiles(&settings),
            "* default: 40°C→35%, 65°C→100%\nHysteresis when cooling down: 0°C\n"
        );
    }

    #[test]
    fn display_list() {
        use radeon_profile_core::parse_edid;
        use radeon_profile_core::testing::{FakeCard, fake_edid};

        let fake = FakeCard::new("card1");
        let card = Card::open(&fake.sysfs(), "card1").unwrap();
        let connectors = [
            Connector {
                name: "DP-1".into(),
                status: ConnectorStatus::Disconnected,
                enabled: false,
                dpms: Some("Off".into()),
                modes: vec![],
                monitor: None,
            },
            Connector {
                name: "DP-2".into(),
                status: ConnectorStatus::Connected,
                enabled: true,
                dpms: Some("On".into()),
                modes: vec!["1920x1200".into(), "1920x1080".into()],
                monitor: parse_edid(&fake_edid()),
            },
        ];
        assert_eq!(
            displays(&card, &connectors),
            "card1: 2 connectors\n  \
             DP-1: disconnected\n  \
             DP-2: connected, enabled, DPMS On\n    \
             Monitor:      DEL DELL U2415\n    \
             Native mode:  1920x1200 @ 59.95 Hz\n    \
             Size:         518 x 324 mm (24.1\")\n    \
             Year:         2017\n    \
             Modes:        1920x1200 1920x1080\n"
        );
    }

    #[test]
    fn stats_table() {
        let mut history = History::default();
        for temp in [40.0, 50.0] {
            history.push(Readings {
                temp_edge_c: Some(temp),
                ..Readings::default()
            });
        }
        assert_eq!(
            stats(&history),
            "                               now       min       avg       max\n\
             Temperature (edge)            50.0      40.0      45.0      50.0  °C\n\
             2 readings\n"
        );
    }

    #[test]
    fn gfx_off_reading() {
        let r = Readings {
            gpu_clock_mhz: Some(0),
            gfx_off: true,
            ..Readings::default()
        };
        assert_eq!(readings_line(&r), "GPU 0 MHz  GPU off");
    }

    #[test]
    fn empty_readings() {
        assert_eq!(readings_line(&Readings::default()), "no readings available");
    }

    #[test]
    fn some_readings() {
        let r = Readings {
            gpu_clock_mhz: Some(2815),
            temp_edge_c: Some(45.4),
            fan_rpm: Some(1200),
            fan_percent: Some(34.9),
            fan_mode: Some(FanMode::Auto),
            vram_used_mib: Some(512),
            vram_total_mib: Some(4096),
            power_w: Some(20.04),
            power_cap_w: Some(90.0),
            power_level: Some(PowerLevel::Auto),
            ..Readings::default()
        };
        assert_eq!(
            readings_line(&r),
            "GPU 2815 MHz  edge 45°C  fan 1200 RPM 35% auto  VRAM 512/4096 MiB  power 20.0/90 W  level auto"
        );
    }
}
