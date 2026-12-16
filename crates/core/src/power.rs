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

    /// What the profile does, for the profiles the power management firmware (SMU) of
    /// amdgpu cards offers. Profiles change how eagerly the firmware raises the clocks, not the
    /// highest clocks. `None` for a name this version does not know.
    pub fn description(&self) -> Option<&'static str> {
        Some(match self.name.as_str() {
            "BOOTUP_DEFAULT" => {
                "The firmware's default: a balance between performance and power. Clocks rise \
                 and fall with the load."
            }
            "3D_FULL_SCREEN" => {
                "For games: clocks rise sooner under load and stay higher, for steadier frame \
                 rates at the cost of more power and heat. Windows selects it for full-screen \
                 games."
            }
            "WINDOW_3D" => {
                "For games and 3D programs in a window: like 3D_FULL_SCREEN, tuned for windowed \
                 use."
            }
            "POWER_SAVING" => {
                "Raises the clocks less eagerly and favours low ones: less power, heat and fan \
                 noise, lower performance under load."
            }
            "VIDEO" => {
                "For video playback: keeps the clocks low and steady, enough for decoding and \
                 showing frames on time without boosting."
            }
            "VR" => {
                "For virtual reality: keeps a high minimum GPU clock while the GPU works, so \
                 that no frame is late. Uses more power."
            }
            "COMPUTE" => {
                "For compute work (OpenCL, ROCm, AI): keeps high minimum GPU and memory clocks \
                 while the GPU works, for long jobs at a steady speed."
            }
            "CUSTOM" => {
                "Uses tuning values written along with it (minimum clocks, boost, reaction to \
                 load). Not offered here: this program does not write those values, which is \
                 close to overclocking."
            }
            _ => return None,
        })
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

/// What a clock is doing, from [`DpmTracker::update`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockNow {
    /// The engine sleeps: the kernel lists an active `S` level (GFXOFF, deep sleep). The sleep
    /// level is the first of [`DpmTracker::levels`].
    Sleep,
    /// At one of the levels, by index in [`DpmTracker::levels`] (never the sleep level).
    Level(usize),
    /// Between two levels. Cards with fine-grained clocks (Navi and later) list the current
    /// clock as an extra level between the lowest and the highest one.
    Between(u32),
}

/// The levels of a clock, stable from one read of `pp_dpm_*` to the next.
///
/// The kernel's list changes with the state of the card: on an RX 6500 XT it reads
/// `S: 0Mhz *, 1: 500Mhz, 2: 2975Mhz` while the engine sleeps, `0: 500Mhz *, 1: 2975Mhz` at the
/// lowest level, and `0: 500Mhz, 1: 1800Mhz *, 2: 2975Mhz` in between. The tracker keeps the
/// levels seen so far: the sleep entry once it appeared (first, as the kernel lists it), and an
/// active entry between two others only once it has also been seen inactive (cards with fixed
/// levels, such as Polaris, list them all).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DpmTracker {
    /// The clock of the sleep level, once seen.
    sleep: Option<u32>,
    levels: std::collections::BTreeSet<u32>,
}

impl DpmTracker {
    /// The levels known so far, in MHz: the sleep level first if the card has one, then the
    /// others, lowest first.
    pub fn levels(&self) -> Vec<u32> {
        self.sleep
            .into_iter()
            .chain(self.levels.iter().copied())
            .collect()
    }

    /// Whether `index` of [`levels`](Self::levels) is where the clock is `now`.
    pub fn is_current(&self, index: usize, now: ClockNow) -> bool {
        match now {
            ClockNow::Sleep => self.sleep.is_some() && index == 0,
            ClockNow::Level(level) => level == index,
            ClockNow::Between(_) => false,
        }
    }

    /// Learns from one read of the list and tells where the clock is. `None` when the list is
    /// empty or has no active entry.
    pub fn update(&mut self, read: &[DpmLevel]) -> Option<ClockNow> {
        let sleep = read.iter().find(|l| l.label == "S");
        if let Some(sleep) = sleep {
            self.sleep = Some(sleep.mhz);
        }
        let levels: Vec<&DpmLevel> = read.iter().filter(|l| l.label != "S").collect();
        let last = levels.len().saturating_sub(1);
        for (index, level) in levels.iter().enumerate() {
            if !level.active || index == 0 || index == last {
                self.levels.insert(level.mhz);
            }
        }
        if sleep.is_some_and(|l| l.active) {
            return Some(ClockNow::Sleep);
        }
        let active = levels.iter().find(|l| l.active)?.mhz;
        let offset = usize::from(self.sleep.is_some());
        Some(match self.levels.iter().position(|&mhz| mhz == active) {
            Some(index) => ClockNow::Level(index + offset),
            None => ClockNow::Between(active),
        })
    }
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
    #[test]
    fn profile_descriptions() {
        let profile = |name: &str| PowerProfile {
            index: 0,
            name: name.to_owned(),
            active: false,
        };
        for name in [
            "BOOTUP_DEFAULT",
            "3D_FULL_SCREEN",
            "POWER_SAVING",
            "VIDEO",
            "VR",
            "COMPUTE",
            "CUSTOM",
            "WINDOW_3D",
        ] {
            assert!(profile(name).description().is_some(), "{name}");
        }
        assert_eq!(profile("SOMETHING_NEW").description(), None);
    }

    #[test]
    fn dpm_tracker_navi_layouts_are_stable() {
        let mut t = DpmTracker::default();
        let sleep = parse_dpm_levels("S: 0Mhz *\n1: 500Mhz \n2: 2975Mhz \n");
        let low = parse_dpm_levels("0: 500Mhz *\n1: 2975Mhz \n");
        let between = parse_dpm_levels("0: 500Mhz \n1: 1800Mhz *\n2: 2975Mhz \n");
        let high = parse_dpm_levels("0: 500Mhz \n1: 2975Mhz *\n");

        assert_eq!(t.update(&low), Some(ClockNow::Level(0)));
        assert_eq!(t.levels(), vec![500, 2975]);
        // The sleep level appears, then stays first.
        assert_eq!(t.update(&sleep), Some(ClockNow::Sleep));
        assert_eq!(t.levels(), vec![0, 500, 2975]);
        assert!(t.is_current(0, ClockNow::Sleep));
        assert_eq!(t.update(&low), Some(ClockNow::Level(1)));
        assert_eq!(t.update(&between), Some(ClockNow::Between(1800)));
        assert_eq!(t.update(&high), Some(ClockNow::Level(2)));
        assert!(t.is_current(2, ClockNow::Level(2)));
        assert!(!t.is_current(1, ClockNow::Between(1800)));
        // The current clock never becomes a level.
        assert_eq!(t.levels(), vec![0, 500, 2975]);
    }

    #[test]
    fn dpm_tracker_fixed_levels() {
        // Polaris: 3 fixed memory levels, the middle one active at first.
        let mut t = DpmTracker::default();
        let middle = parse_dpm_levels("0: 300Mhz \n1: 1000Mhz *\n2: 2000Mhz \n");
        let top = parse_dpm_levels("0: 300Mhz \n1: 1000Mhz \n2: 2000Mhz *\n");
        assert_eq!(t.update(&middle), Some(ClockNow::Between(1000)));
        assert_eq!(t.update(&top), Some(ClockNow::Level(2)));
        assert_eq!(t.update(&middle), Some(ClockNow::Level(1)));
        assert_eq!(t.levels(), vec![300, 1000, 2000]);
        // Without a sleep level, nothing is current while "asleep".
        assert!(!t.is_current(0, ClockNow::Sleep));

        assert_eq!(t.update(&[]), None);
    }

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
