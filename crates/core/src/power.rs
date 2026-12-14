use std::fmt;
use std::str::FromStr;

use crate::error::Error;

/// Value of `power_dpm_force_performance_level`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PowerLevel {
    Auto,
    Low,
    High,
    Manual,
    ProfileStandard,
    ProfileMinSclk,
    ProfileMinMclk,
    ProfilePeak,
}

impl PowerLevel {
    pub const ALL: [PowerLevel; 8] = [
        Self::Auto,
        Self::Low,
        Self::High,
        Self::Manual,
        Self::ProfileStandard,
        Self::ProfileMinSclk,
        Self::ProfileMinMclk,
        Self::ProfilePeak,
    ];

    /// The keyword the kernel uses.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Low => "low",
            Self::High => "high",
            Self::Manual => "manual",
            Self::ProfileStandard => "profile_standard",
            Self::ProfileMinSclk => "profile_min_sclk",
            Self::ProfileMinMclk => "profile_min_mclk",
            Self::ProfilePeak => "profile_peak",
        }
    }
}

impl fmt::Display for PowerLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PowerLevel {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|level| level.as_str() == s)
            .ok_or_else(|| Error::invalid("power level", format!("unknown keyword {s:?}")))
    }
}

/// One entry of `pp_power_profile_mode`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerProfile {
    pub index: u32,
    pub name: String,
    pub active: bool,
}

impl PowerProfile {
    /// `CUSTOM` needs extra parameters, so it cannot be selected by its index alone.
    pub fn is_custom(&self) -> bool {
        self.name == "CUSTOM"
    }
}

/// Parses `pp_power_profile_mode`.
///
/// Profile lines start with the index followed by the name: ` 1 3D_FULL_SCREEN :` (RDNA,
/// followed by per-clock detail lines such as `0( GFXCLK) ...`) or `  1 3D_FULL_SCREEN *: 0 ...`
/// (older GPUs, parameters on the same line). The active profile is marked with `*`.
pub fn parse_power_profiles(text: &str) -> Vec<PowerProfile> {
    text.lines()
        .filter_map(|line| {
            let head = line.split(':').next()?;
            if head.len() == line.len() {
                return None; // no ':' -> header line
            }
            let mut tokens = head.split_whitespace();
            let index = tokens.next()?.parse().ok()?;
            let name = tokens.next()?.trim_end_matches('*').to_owned();
            if name.is_empty() {
                return None;
            }
            Some(PowerProfile {
                index,
                name,
                active: head.contains('*'),
            })
        })
        .collect()
}

/// One entry of `pp_dpm_sclk` or `pp_dpm_mclk`, such as `1: 2815Mhz *`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DpmLevel {
    /// Usually the level index; some kernels add an `S` (sleep) level.
    pub label: String,
    pub mhz: u32,
    pub active: bool,
}

pub fn parse_dpm_levels(text: &str) -> Vec<DpmLevel> {
    text.lines()
        .filter_map(|line| {
            let (label, rest) = line.split_once(':')?;
            let rest = rest.trim();
            let digits_end = rest
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len());
            Some(DpmLevel {
                label: label.trim().to_owned(),
                mhz: rest[..digits_end].parse().ok()?,
                active: rest.ends_with('*'),
            })
        })
        .collect()
}

/// One entry of `pp_dpm_pcie`, such as `1: 16.0GT/s, x4 619Mhz *`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PcieLevel {
    pub label: String,
    /// Transfer rate as the kernel writes it, such as `16.0GT/s`.
    pub speed: String,
    pub lanes: u32,
    pub active: bool,
}

pub fn parse_pcie_levels(text: &str) -> Vec<PcieLevel> {
    text.lines()
        .filter_map(|line| {
            let (label, rest) = line.split_once(':')?;
            let rest = rest.trim();
            let (speed, rest) = rest.split_once(',')?;
            let lanes = rest
                .split_whitespace()
                .next()?
                .strip_prefix('x')?
                .parse()
                .ok()?;
            Some(PcieLevel {
                label: label.trim().to_owned(),
                speed: speed.trim().to_owned(),
                lanes,
                active: rest.ends_with('*'),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::PP_POWER_PROFILE_MODE;

    #[test]
    fn power_level_keywords_round_trip() {
        for level in PowerLevel::ALL {
            assert_eq!(level.as_str().parse::<PowerLevel>().unwrap(), level);
        }
        assert!("turbo".parse::<PowerLevel>().is_err());
        assert!("auto\n".parse::<PowerLevel>().is_err());
    }

    #[test]
    fn rdna_power_profiles() {
        let profiles = parse_power_profiles(PP_POWER_PROFILE_MODE);
        let names: Vec<_> = profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "BOOTUP_DEFAULT",
                "3D_FULL_SCREEN",
                "POWER_SAVING",
                "VIDEO",
                "VR",
                "COMPUTE",
                "CUSTOM"
            ]
        );
        assert_eq!(
            profiles.iter().map(|p| p.index).collect::<Vec<_>>(),
            [0, 1, 2, 3, 4, 5, 6]
        );
        assert!(profiles[0].active);
        assert!(profiles[1..].iter().all(|p| !p.active));
        assert!(profiles[6].is_custom());
    }

    #[test]
    fn older_power_profiles() {
        let text = "NUM        MODE_NAME     SCLK_UP_HYST   SCLK_DOWN_HYST\n  \
                    0   BOOTUP_DEFAULT:        -             -\n  \
                    1 3D_FULL_SCREEN *:        0           100\n  \
                    2     POWER_SAVING:       10             0\n";
        let profiles = parse_power_profiles(text);
        assert_eq!(profiles.len(), 3);
        assert_eq!(profiles[1].name, "3D_FULL_SCREEN");
        assert!(profiles[1].active);
        assert!(!profiles[0].active && !profiles[2].active);
    }

    #[test]
    fn dpm_levels() {
        let levels = parse_dpm_levels("0: 500Mhz\n1: 2815Mhz *\nS: 19Mhz\n");
        assert_eq!(
            levels,
            [
                DpmLevel {
                    label: "0".into(),
                    mhz: 500,
                    active: false
                },
                DpmLevel {
                    label: "1".into(),
                    mhz: 2815,
                    active: true
                },
                DpmLevel {
                    label: "S".into(),
                    mhz: 19,
                    active: false
                },
            ]
        );
        assert!(parse_dpm_levels("garbage\n0: Mhz\n").is_empty());
    }

    #[test]
    fn pcie_levels() {
        let levels = parse_pcie_levels("0: 2.5GT/s, x1 81Mhz \n1: 16.0GT/s, x4 619Mhz *\n");
        assert_eq!(
            levels,
            [
                PcieLevel {
                    label: "0".into(),
                    speed: "2.5GT/s".into(),
                    lanes: 1,
                    active: false
                },
                PcieLevel {
                    label: "1".into(),
                    speed: "16.0GT/s".into(),
                    lanes: 4,
                    active: true
                },
            ]
        );
        assert!(parse_pcie_levels("0: 500Mhz *\n").is_empty());
    }
}
