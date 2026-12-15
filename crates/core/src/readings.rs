use crate::card::Card;
use crate::control::FanMode;
use crate::power::{
    DpmLevel, PcieLevel, PowerLevel, PowerProfile, parse_dpm_levels, parse_pcie_levels,
    parse_power_profiles,
};
use crate::sysfs::{read_parsed, read_string};

/// The highest `temp<N>_input` index that is looked at.
const MAX_TEMP_SENSORS: u32 = 8;

/// Below this, `in0_input` is not a real core voltage: the graphics engine is powered off.
///
/// With GFXOFF, the GPU cuts the power of its graphics engine between frames, and the sensor
/// then reads a few millivolts (6 mV on an RX 6500 XT). A running engine never needs less than
/// a few hundred millivolts.
pub const GFX_OFF_MAX_MV: u32 = 100;

/// A snapshot of the values that change while the GPU runs. `None` means not available.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Readings {
    pub gpu_clock_mhz: Option<u32>,
    pub mem_clock_mhz: Option<u32>,
    /// Core voltage; `None` while the graphics engine is off (see [`Readings::gfx_off`]).
    pub gpu_voltage_mv: Option<u32>,
    /// The graphics engine was powered off (GFXOFF) when the card was read.
    pub gfx_off: bool,
    pub temp_edge_c: Option<f32>,
    pub temp_junction_c: Option<f32>,
    pub temp_mem_c: Option<f32>,
    pub fan_rpm: Option<u32>,
    pub fan_percent: Option<f32>,
    pub fan_mode: Option<FanMode>,
    pub gpu_busy_percent: Option<u32>,
    /// Load of the memory controller.
    pub mem_busy_percent: Option<u32>,
    pub vram_used_mib: Option<u64>,
    pub vram_total_mib: Option<u64>,
    /// System memory mapped for the GPU (GTT).
    pub gtt_used_mib: Option<u64>,
    pub gtt_total_mib: Option<u64>,
    pub power_w: Option<f32>,
    pub power_cap_w: Option<f32>,
    pub power_level: Option<PowerLevel>,
}

/// Values that do not change while the GPU runs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Limits {
    pub pwm_max: Option<u32>,
    pub temp_crit_c: Option<f32>,
    pub power_cap_min_w: Option<f32>,
    pub power_cap_max_w: Option<f32>,
    pub power_cap_default_w: Option<f32>,
}

/// Hardware details that do not change while the GPU runs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub vbios_version: Option<String>,
    /// Manufacturer of the VRAM chips, such as `samsung`.
    pub vram_vendor: Option<String>,
    pub vram_total_mib: Option<u64>,
    /// PCIe link as the PCI bus reports it.
    pub pcie_link: Option<PcieLink>,
}

/// `current_link_speed`/`width` and `max_link_speed`/`width` of the PCI device.
///
/// On cards with an internal PCIe switch (such as Navi 24) this is the link between the
/// switch and the GPU; [`Card::dpm_pcie`] then gives the link to the motherboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PcieLink {
    /// Such as `16.0 GT/s PCIe`.
    pub speed: String,
    pub width: u32,
    pub max_speed: Option<String>,
    pub max_width: Option<u32>,
}

const MIB: u64 = 1024 * 1024;

fn microwatts_to_watts(value: u64) -> f32 {
    value as f32 / 1_000_000.0
}

fn millidegrees_to_celsius(value: i64) -> f32 {
    value as f32 / 1000.0
}

impl Card {
    fn hwmon<T: std::str::FromStr>(&self, file: &str) -> Option<T> {
        read_parsed(&self.hwmon_file(file)?)
    }

    fn device<T: std::str::FromStr>(&self, file: &str) -> Option<T> {
        read_parsed(&self.device_file(file))
    }

    /// Reads all the current values.
    pub fn read(&self) -> Readings {
        let mut readings = Readings {
            gpu_clock_mhz: self
                .hwmon::<u64>("freq1_input")
                .map(|hz| (hz / 1_000_000) as u32)
                .or_else(|| active_mhz(&self.dpm_sclk())),
            mem_clock_mhz: self
                .hwmon::<u64>("freq2_input")
                .map(|hz| (hz / 1_000_000) as u32)
                .or_else(|| active_mhz(&self.dpm_mclk())),
            fan_rpm: self.hwmon("fan1_input"),
            fan_percent: self.fan_percent(),
            fan_mode: self.fan_mode(),
            gpu_busy_percent: self.device("gpu_busy_percent"),
            mem_busy_percent: self.device("mem_busy_percent"),
            vram_used_mib: self.device::<u64>("mem_info_vram_used").map(|b| b / MIB),
            vram_total_mib: self.device::<u64>("mem_info_vram_total").map(|b| b / MIB),
            gtt_used_mib: self.device::<u64>("mem_info_gtt_used").map(|b| b / MIB),
            gtt_total_mib: self.device::<u64>("mem_info_gtt_total").map(|b| b / MIB),
            // Newer kernels replace power1_average by power1_input on some GPUs.
            power_w: self
                .hwmon("power1_average")
                .or_else(|| self.hwmon("power1_input"))
                .map(microwatts_to_watts),
            power_cap_w: self.hwmon("power1_cap").map(microwatts_to_watts),
            power_level: self.power_level(),
            ..Readings::default()
        };

        match self.hwmon::<u32>("in0_input") {
            Some(mv) if mv < GFX_OFF_MAX_MV => readings.gfx_off = true,
            mv => readings.gpu_voltage_mv = mv,
        }

        for index in 1..=MAX_TEMP_SENSORS {
            let Some(value) = self.hwmon::<i64>(&format!("temp{index}_input")) else {
                continue;
            };
            let label = self
                .hwmon_file(&format!("temp{index}_label"))
                .and_then(|path| read_string(&path));
            let slot = match (label.as_deref(), index) {
                (Some("edge"), _) | (None, 1) => &mut readings.temp_edge_c,
                (Some("junction"), _) => &mut readings.temp_junction_c,
                (Some("mem"), _) => &mut readings.temp_mem_c,
                _ => continue,
            };
            *slot = Some(millidegrees_to_celsius(value));
        }

        readings
    }

    pub fn limits(&self) -> Limits {
        Limits {
            pwm_max: self.pwm_max(),
            temp_crit_c: self.hwmon("temp1_crit").map(millidegrees_to_celsius),
            power_cap_min_w: self.hwmon("power1_cap_min").map(microwatts_to_watts),
            power_cap_max_w: self.hwmon("power1_cap_max").map(microwatts_to_watts),
            power_cap_default_w: self.hwmon("power1_cap_default").map(microwatts_to_watts),
        }
    }

    pub fn info(&self) -> Info {
        let text = |file: &str| read_string(&self.device_file(file));
        let pcie_link = text("current_link_speed").and_then(|speed| {
            Some(PcieLink {
                speed,
                width: self.device("current_link_width")?,
                max_speed: text("max_link_speed"),
                max_width: self.device("max_link_width"),
            })
        });
        Info {
            vbios_version: text("vbios_version"),
            vram_vendor: text("mem_info_vram_vendor"),
            vram_total_mib: self.device::<u64>("mem_info_vram_total").map(|b| b / MIB),
            pcie_link,
        }
    }

    pub fn power_level(&self) -> Option<PowerLevel> {
        read_string(&self.device_file("power_dpm_force_performance_level"))?
            .parse()
            .ok()
    }

    /// Entries of `pp_power_profile_mode`; empty when not supported.
    pub fn power_profiles(&self) -> Vec<PowerProfile> {
        read_string(&self.device_file("pp_power_profile_mode"))
            .map(|text| parse_power_profiles(&text))
            .unwrap_or_default()
    }

    /// GPU clock levels (`pp_dpm_sclk`); empty when not supported.
    pub fn dpm_sclk(&self) -> Vec<DpmLevel> {
        self.dpm_levels("pp_dpm_sclk")
    }

    /// Memory clock levels (`pp_dpm_mclk`); empty when not supported.
    pub fn dpm_mclk(&self) -> Vec<DpmLevel> {
        self.dpm_levels("pp_dpm_mclk")
    }

    /// Data fabric clock levels (`pp_dpm_fclk`); empty when not supported.
    pub fn dpm_fclk(&self) -> Vec<DpmLevel> {
        self.dpm_levels("pp_dpm_fclk")
    }

    /// SoC clock levels (`pp_dpm_socclk`); empty when not supported.
    pub fn dpm_socclk(&self) -> Vec<DpmLevel> {
        self.dpm_levels("pp_dpm_socclk")
    }

    /// Display controller clock levels (`pp_dpm_dcefclk`); empty when not supported.
    pub fn dpm_dcefclk(&self) -> Vec<DpmLevel> {
        self.dpm_levels("pp_dpm_dcefclk")
    }

    /// PCIe link levels (`pp_dpm_pcie`); empty when not supported.
    pub fn dpm_pcie(&self) -> Vec<PcieLevel> {
        read_string(&self.device_file("pp_dpm_pcie"))
            .map(|text| parse_pcie_levels(&text))
            .unwrap_or_default()
    }

    fn dpm_levels(&self, file: &str) -> Vec<DpmLevel> {
        read_string(&self.device_file(file))
            .map(|text| parse_dpm_levels(&text))
            .unwrap_or_default()
    }

    pub fn fan_mode(&self) -> Option<FanMode> {
        FanMode::from_pwm_enable(self.hwmon("pwm1_enable")?)
    }

    /// Fan speed as a percentage of `pwm1_max`.
    pub fn fan_percent(&self) -> Option<f32> {
        let pwm: u32 = self.hwmon("pwm1")?;
        let max = self.pwm_max()?;
        (max > 0).then(|| pwm as f32 * 100.0 / max as f32)
    }

    pub(crate) fn pwm_max(&self) -> Option<u32> {
        self.hwmon("pwm1_max")
    }

    /// Converts a fan speed percentage to a `pwm1` value, rounded and clamped to `pwm1_max`.
    pub fn pwm_for_percent(&self, percent: f32) -> Option<u32> {
        let max = self.pwm_max()?;
        let percent = percent.clamp(0.0, 100.0);
        Some(((percent * max as f32 / 100.0).round() as u32).min(max))
    }

    pub fn has_fan_control(&self) -> bool {
        self.hwmon_file("pwm1").is_some_and(|p| p.exists())
            && self.hwmon_file("pwm1_enable").is_some_and(|p| p.exists())
    }

    pub fn has_power_cap(&self) -> bool {
        self.hwmon_file("power1_cap").is_some_and(|p| p.exists())
    }
}

fn active_mhz(levels: &[DpmLevel]) -> Option<u32> {
    levels
        .iter()
        .find(|level| level.active)
        .map(|level| level.mhz)
}

#[cfg(test)]
mod tests {
    use crate::testing::FakeCard;
    use crate::{Card, FanMode, PowerLevel};

    fn open(fake: &FakeCard) -> Card {
        Card::open(&fake.sysfs(), fake.name()).unwrap()
    }

    #[test]
    fn reads_everything() {
        let fake = FakeCard::new("card1");
        let r = open(&fake).read();

        assert_eq!(r.gpu_clock_mhz, Some(2815));
        assert_eq!(r.mem_clock_mhz, Some(1124));
        assert_eq!(r.gpu_voltage_mv, Some(1050));
        assert!(!r.gfx_off);
        assert_eq!(r.temp_edge_c, Some(45.0));
        assert_eq!(r.temp_junction_c, Some(50.0));
        assert_eq!(r.temp_mem_c, Some(48.0));
        assert_eq!(r.fan_rpm, Some(1200));
        assert_eq!(r.fan_percent.map(f32::round), Some(35.0));
        assert_eq!(r.fan_mode, Some(FanMode::Auto));
        assert_eq!(r.gpu_busy_percent, Some(12));
        assert_eq!(r.mem_busy_percent, Some(3));
        assert_eq!(r.gtt_used_mib, Some(71));
        assert_eq!(r.gtt_total_mib, Some(15491));
        assert_eq!(r.vram_used_mib, Some(512));
        assert_eq!(r.vram_total_mib, Some(4096));
        assert_eq!(r.power_w, Some(20.0));
        assert_eq!(r.power_cap_w, Some(90.0));
        assert_eq!(r.power_level, Some(PowerLevel::Auto));
    }

    #[test]
    fn missing_files_are_none() {
        let fake = FakeCard::new("card1");
        for file in [
            "freq1_input",
            "freq2_input",
            "fan1_input",
            "pwm1",
            "power1_average",
        ] {
            fake.remove_hwmon(file);
        }
        fake.set_hwmon("power1_input", "15500000\n");
        let card = open(&fake);
        let r = card.read();

        // Clocks fall back to the active DPM level.
        assert_eq!(r.gpu_clock_mhz, Some(2815));
        assert_eq!(r.mem_clock_mhz, Some(1124));
        assert_eq!(r.fan_rpm, None);
        assert_eq!(r.fan_percent, None);
        assert_eq!(r.power_w, Some(15.5));
        assert!(!card.has_fan_control());
    }

    #[test]
    fn gfx_off_has_no_voltage() {
        let fake = FakeCard::new("card1");
        fake.set_hwmon("in0_input", "6\n");
        let r = open(&fake).read();
        assert!(r.gfx_off);
        assert_eq!(r.gpu_voltage_mv, None);

        fake.set_hwmon("in0_input", "700\n");
        let r = open(&fake).read();
        assert!(!r.gfx_off);
        assert_eq!(r.gpu_voltage_mv, Some(700));

        fake.remove_hwmon("in0_input");
        let r = open(&fake).read();
        assert!(!r.gfx_off);
        assert_eq!(r.gpu_voltage_mv, None);
    }

    #[test]
    fn unlabelled_temp1_is_edge() {
        let fake = FakeCard::new("card1");
        fake.remove_hwmon("temp1_label");
        assert_eq!(open(&fake).read().temp_edge_c, Some(45.0));
    }

    #[test]
    fn limits_and_conversions() {
        let fake = FakeCard::new("card1");
        let card = open(&fake);
        let limits = card.limits();
        assert_eq!(limits.pwm_max, Some(255));
        assert_eq!(limits.temp_crit_c, Some(100.0));
        assert_eq!(limits.power_cap_min_w, Some(0.0));
        assert_eq!(limits.power_cap_max_w, Some(107.0));
        assert_eq!(limits.power_cap_default_w, Some(90.0));

        assert_eq!(card.pwm_for_percent(0.0), Some(0));
        assert_eq!(card.pwm_for_percent(50.0), Some(128));
        assert_eq!(card.pwm_for_percent(100.0), Some(255));
        assert_eq!(card.pwm_for_percent(150.0), Some(255));
        assert_eq!(card.pwm_for_percent(-5.0), Some(0));
        assert!(card.has_fan_control());
        assert!(card.has_power_cap());
        assert_eq!(card.dpm_sclk().len(), 2);
        assert_eq!(card.dpm_mclk().len(), 3);
        assert_eq!(card.power_profiles().len(), 7);
        assert_eq!(card.dpm_fclk().len(), 3);
        assert_eq!(card.dpm_socclk().len(), 3);
        assert_eq!(card.dpm_pcie().len(), 2);
        assert!(card.dpm_dcefclk().is_empty());
    }

    #[test]
    fn info() {
        let fake = FakeCard::new("card1");
        let info = open(&fake).info();
        assert_eq!(info.vbios_version.as_deref(), Some("113-V508MECH-2OC"));
        assert_eq!(info.vram_vendor.as_deref(), Some("samsung"));
        assert_eq!(info.vram_total_mib, Some(4096));
        let link = info.pcie_link.unwrap();
        assert_eq!(link.speed, "16.0 GT/s PCIe");
        assert_eq!(link.width, 16);
        assert_eq!(link.max_width, Some(16));

        fake.remove_device("current_link_width");
        assert_eq!(open(&fake).info().pcie_link, None);
    }
}
