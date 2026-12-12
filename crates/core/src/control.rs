//! Changing settings. Writing needs root: in practice only the daemon calls these.
//!
//! Only the attributes of [`Attribute`] can be written, and only in the card's own device or
//! hwmon directory. Every value is validated before it is written.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use crate::card::Card;
use crate::error::{Error, Result};
use crate::power::PowerLevel;
use crate::sysfs::read_parsed;

/// The sysfs attributes that may be written: the allowlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Attribute {
    Pwm1,
    Pwm1Enable,
    PowerDpmForcePerformanceLevel,
    PpPowerProfileMode,
    Power1Cap,
}

impl Attribute {
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Pwm1 => "pwm1",
            Self::Pwm1Enable => "pwm1_enable",
            Self::PowerDpmForcePerformanceLevel => "power_dpm_force_performance_level",
            Self::PpPowerProfileMode => "pp_power_profile_mode",
            Self::Power1Cap => "power1_cap",
        }
    }

    fn in_hwmon(self) -> bool {
        matches!(self, Self::Pwm1 | Self::Pwm1Enable | Self::Power1Cap)
    }
}

/// Fan control mode (`pwm1_enable`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FanMode {
    /// The speed is set through `pwm1`.
    Manual,
    /// The firmware controls the fan.
    Auto,
}

impl FanMode {
    pub fn pwm_enable(self) -> u32 {
        match self {
            Self::Manual => 1,
            Self::Auto => 2,
        }
    }

    /// `0` (no control, full speed) and unknown values give `None`.
    pub fn from_pwm_enable(value: u32) -> Option<Self> {
        match value {
            1 => Some(Self::Manual),
            2 => Some(Self::Auto),
            _ => None,
        }
    }
}

impl Card {
    pub fn set_fan_mode(&self, mode: FanMode) -> Result<()> {
        self.write(Attribute::Pwm1Enable, &mode.pwm_enable().to_string())
    }

    /// Sets the raw `pwm1` value, from 0 to `pwm1_max`. The fan must be in manual mode.
    pub fn set_fan_pwm(&self, pwm: u32) -> Result<()> {
        let max = self
            .pwm_max()
            .ok_or_else(|| self.unsupported("fan control"))?;
        if pwm > max {
            return Err(Error::invalid(
                "fan PWM",
                format!("{pwm} is above pwm1_max ({max})"),
            ));
        }
        self.write(Attribute::Pwm1, &pwm.to_string())
    }

    pub fn set_power_level(&self, level: PowerLevel) -> Result<()> {
        self.write(Attribute::PowerDpmForcePerformanceLevel, level.as_str())
    }

    /// Selects an entry of `pp_power_profile_mode` by index. `CUSTOM` is refused.
    pub fn set_power_profile(&self, index: u32) -> Result<()> {
        let profiles = self.power_profiles();
        if profiles.is_empty() {
            return Err(self.unsupported("power profiles"));
        }
        match profiles.iter().find(|p| p.index == index) {
            None => Err(Error::invalid(
                "power profile",
                format!("no profile with index {index}"),
            )),
            Some(p) if p.is_custom() => Err(Error::invalid(
                "power profile",
                "the CUSTOM profile is not supported",
            )),
            Some(_) => self.write(Attribute::PpPowerProfileMode, &index.to_string()),
        }
    }

    /// Sets the power cap in microwatts, within `power1_cap_min..=power1_cap_max`.
    pub fn set_power_cap(&self, microwatts: u64) -> Result<()> {
        let bound = |file| -> Result<u64> {
            let path = self
                .hwmon_file(file)
                .ok_or_else(|| self.unsupported("power cap"))?;
            read_parsed(&path).ok_or_else(|| self.unsupported("power cap"))
        };
        let (min, max) = (bound("power1_cap_min")?, bound("power1_cap_max")?);
        if microwatts == 0 || microwatts < min || microwatts > max {
            return Err(Error::invalid(
                "power cap",
                format!("{microwatts} µW is outside {min}..={max} µW"),
            ));
        }
        self.write(Attribute::Power1Cap, &microwatts.to_string())
    }

    fn unsupported(&self, feature: &'static str) -> Error {
        Error::Unsupported {
            card: self.name().to_owned(),
            feature,
        }
    }

    /// Writes `value` to an allowlisted attribute after resolving its real path.
    fn write(&self, attribute: Attribute, value: &str) -> Result<()> {
        let dir: &Path = if attribute.in_hwmon() {
            self.hwmon_dir()
                .ok_or_else(|| self.unsupported(attribute.file_name()))?
        } else {
            self.device_dir()
        };
        let path = dir.join(attribute.file_name());

        // `dir` is canonical: the real file must be the attribute itself, directly in it, so a
        // symlink cannot redirect the write elsewhere.
        let real = path.canonicalize().map_err(|err| Error::io(&path, err))?;
        if real.parent() != Some(dir)
            || real.file_name().and_then(|n| n.to_str()) != Some(attribute.file_name())
        {
            return Err(Error::PathEscape(path));
        }

        log::info!("{}: writing {value:?} to {}", self.name(), real.display());
        let mut file = OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&real)
            .map_err(|err| Error::io(&real, err))?;
        file.write_all(format!("{value}\n").as_bytes())
            .map_err(|err| Error::io(&real, err))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeCard;

    fn open(fake: &FakeCard) -> Card {
        Card::open(&fake.sysfs(), fake.name()).unwrap()
    }

    #[test]
    fn fan() {
        let fake = FakeCard::new("card1");
        let card = open(&fake);

        card.set_fan_mode(FanMode::Manual).unwrap();
        assert_eq!(fake.hwmon("pwm1_enable"), "1\n");
        card.set_fan_pwm(128).unwrap();
        assert_eq!(fake.hwmon("pwm1"), "128\n");
        card.set_fan_mode(FanMode::Auto).unwrap();
        assert_eq!(fake.hwmon("pwm1_enable"), "2\n");

        assert!(matches!(
            card.set_fan_pwm(256),
            Err(Error::InvalidValue { .. })
        ));
        assert_eq!(fake.hwmon("pwm1"), "128\n");
    }

    #[test]
    fn power_level_and_profile() {
        let fake = FakeCard::new("card1");
        let card = open(&fake);

        card.set_power_level(PowerLevel::Manual).unwrap();
        assert_eq!(fake.device("power_dpm_force_performance_level"), "manual\n");

        card.set_power_profile(1).unwrap();
        assert_eq!(fake.device("pp_power_profile_mode"), "1\n");
    }

    #[test]
    fn power_profile_validation() {
        let fake = FakeCard::new("card1");
        let card = open(&fake);

        assert!(matches!(
            card.set_power_profile(6),
            Err(Error::InvalidValue { .. })
        ));
        assert!(matches!(
            card.set_power_profile(42),
            Err(Error::InvalidValue { .. })
        ));
    }

    #[test]
    fn power_cap_range() {
        let fake = FakeCard::new("card1");
        let card = open(&fake);

        card.set_power_cap(80_000_000).unwrap();
        assert_eq!(fake.hwmon("power1_cap"), "80000000\n");
        assert!(card.set_power_cap(0).is_err());
        assert!(card.set_power_cap(107_000_001).is_err());
        assert_eq!(fake.hwmon("power1_cap"), "80000000\n");

        fake.remove_hwmon("power1_cap_max");
        assert!(matches!(
            card.set_power_cap(80_000_000),
            Err(Error::Unsupported { .. })
        ));
    }

    #[test]
    fn missing_attribute_is_an_error() {
        let fake = FakeCard::new("card1");
        fake.remove_hwmon("pwm1_enable");
        let card = open(&fake);
        assert!(matches!(
            card.set_fan_mode(FanMode::Auto),
            Err(Error::Io { .. })
        ));
    }

    #[test]
    fn symlinked_attribute_is_refused() {
        let fake = FakeCard::new("card1");
        let target = fake.root().join("victim");
        std::fs::write(&target, "untouched\n").unwrap();
        fake.remove_hwmon("pwm1_enable");
        std::os::unix::fs::symlink(&target, fake.hwmon_dir().join("pwm1_enable")).unwrap();

        let card = open(&fake);
        assert!(matches!(
            card.set_fan_mode(FanMode::Auto),
            Err(Error::PathEscape(_))
        ));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched\n");
    }
}
