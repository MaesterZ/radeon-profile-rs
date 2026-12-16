//! Detection, monitoring and control of AMD GPUs driven by the `amdgpu` kernel driver.
//!
//! Everything is read from sysfs (`/sys/class/drm/card*/device` and its hwmon directory), so
//! monitoring works as a normal user. Writing (fan, power level, power profile, power cap)
//! needs root, which is the job of `radeon-profile-daemon`.
//!
//! Every feature is optional: a missing sysfs file shows up as `None` or as an empty list,
//! never as an error.
//!
//! The sysfs root is configurable ([`Sysfs::new`]) so tests can run against a fake tree.

mod card;
mod control;
mod display;
mod error;
pub mod events;
pub mod fan;
pub mod history;
pub mod launch;
mod power;
mod process;
mod readings;
#[cfg(feature = "settings")]
pub mod settings;
mod sysfs;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;

pub use card::{Card, detect_cards, is_valid_card_name};
pub use control::{Attribute, FanMode};
pub use display::{Connector, ConnectorStatus, Monitor, Timing, parse_edid};
pub use error::{Error, Result};
pub use power::{
    ClockNow, DpmLevel, DpmTracker, PcieLevel, PowerLevel, PowerProfile, parse_dpm_levels,
    parse_pcie_levels, parse_power_profiles,
};
pub use process::{Process, Processes, Procfs};
pub use readings::{Info, Limits, PcieLink, Readings};
pub use sysfs::Sysfs;
