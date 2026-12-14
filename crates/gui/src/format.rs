//! Text output of the command-line front-end.

use std::fmt::Write;

use radeon_profile_core::fan::FanCurve;
use radeon_profile_core::settings::Settings;
use radeon_profile_core::{Card, FanMode, PowerLevel, Readings};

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
    if let Some(v) = r.gpu_voltage_mv {
        parts.push(format!("{v} mV"));
    }
    if let Some(v) = r.gpu_busy_percent {
        parts.push(format!("load {v}%"));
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
    ] {
        if !levels.is_empty() {
            let levels: Vec<String> = levels
                .iter()
                .map(|l| {
                    let text = format!("{}: {} MHz", l.label, l.mhz);
                    if l.active { format!("[{text}]") } else { text }
                })
                .collect();
            let _ = writeln!(out, "  {:<15} {}", format!("{name}:"), levels.join("  "));
        }
    }

    let _ = writeln!(out, "  Now:            {}", readings_line(&card.read()));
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
