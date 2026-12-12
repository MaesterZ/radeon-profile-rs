use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::sysfs::{Sysfs, read_string};

/// Where distributions install the PCI ID database, relative to the root.
const PCI_IDS_FILES: [&str; 3] = [
    "usr/share/hwdata/pci.ids",
    "usr/share/misc/pci.ids",
    "usr/share/pci.ids",
];

/// An AMD GPU driven by `amdgpu`, as found in `/sys/class/drm/card<N>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    name: String,
    /// Canonical device directory (`/sys/devices/pci.../0000:03:00.0`).
    device: PathBuf,
    /// Canonical hwmon directory, when the card has one.
    hwmon: Option<PathBuf>,
    pci_slot: Option<String>,
    pci_id: Option<(u16, u16)>,
    model: Option<String>,
}

/// Lists the amdgpu cards, ordered by card index. Other cards are skipped.
pub fn detect_cards(sysfs: &Sysfs) -> Vec<Card> {
    let drm = sysfs.path("sys/class/drm");
    let entries = match std::fs::read_dir(&drm) {
        Ok(entries) => entries,
        Err(err) => {
            log::warn!("cannot list {}: {err}", drm.display());
            return Vec::new();
        }
    };

    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| is_valid_card_name(name))
        .collect();
    names.sort_by_key(|name| card_index(name));

    names
        .iter()
        .filter_map(|name| match Card::open(sysfs, name) {
            Ok(card) => Some(card),
            Err(err) => {
                log::debug!("skipping {name}: {err}");
                None
            }
        })
        .collect()
}

/// `card` followed by digits only, such as `card0`. Connectors (`card0-DP-1`) do not match.
pub fn is_valid_card_name(name: &str) -> bool {
    name.strip_prefix("card")
        .is_some_and(|index| !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()))
}

fn card_index(name: &str) -> u64 {
    name.trim_start_matches("card").parse().unwrap_or(u64::MAX)
}

impl Card {
    /// Opens `/sys/class/drm/<name>`, which must be an amdgpu card.
    pub fn open(sysfs: &Sysfs, name: &str) -> Result<Self> {
        if !is_valid_card_name(name) {
            return Err(Error::InvalidCardName(name.to_owned()));
        }

        let link = sysfs.path("sys/class/drm").join(name).join("device");
        let device = link.canonicalize().map_err(|err| Error::io(&link, err))?;

        let uevent = read_string(&device.join("uevent")).unwrap_or_default();
        let value = |key: &str| {
            uevent
                .lines()
                .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
                .map(str::to_owned)
        };

        if value("DRIVER").as_deref() != Some("amdgpu") {
            return Err(Error::NotAmdgpu(name.to_owned()));
        }

        let pci_id = value("PCI_ID").and_then(|id| parse_pci_id(&id));
        let model = pci_id.and_then(|(vendor, device)| lookup_pci_name(sysfs, vendor, device));

        Ok(Self {
            name: name.to_owned(),
            hwmon: find_hwmon(&device),
            device,
            pci_slot: value("PCI_SLOT_NAME"),
            pci_id,
            model,
        })
    }

    /// `card<N>`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Canonical device directory.
    pub fn device_dir(&self) -> &Path {
        &self.device
    }

    /// Canonical hwmon directory (temperatures, fan, power), if any.
    pub fn hwmon_dir(&self) -> Option<&Path> {
        self.hwmon.as_deref()
    }

    /// PCI address, such as `0000:03:00.0`.
    pub fn pci_slot(&self) -> Option<&str> {
        self.pci_slot.as_deref()
    }

    /// PCI vendor and device ID.
    pub fn pci_id(&self) -> Option<(u16, u16)> {
        self.pci_id
    }

    /// Marketing name from the PCI ID database, such as `Navi 24 [Radeon RX 6400/6500 XT/6500M]`.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    pub(crate) fn device_file(&self, name: &str) -> PathBuf {
        self.device.join(name)
    }

    pub(crate) fn hwmon_file(&self, name: &str) -> Option<PathBuf> {
        self.hwmon.as_ref().map(|dir| dir.join(name))
    }
}

/// First `hwmon*` directory under the device, canonicalized.
fn find_hwmon(device: &Path) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(device.join("hwmon"))
        .ok()?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("hwmon"))
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    dirs.into_iter().find_map(|dir| dir.canonicalize().ok())
}

/// `1002:743F` -> `(0x1002, 0x743f)`.
fn parse_pci_id(id: &str) -> Option<(u16, u16)> {
    let (vendor, device) = id.split_once(':')?;
    Some((
        u16::from_str_radix(vendor, 16).ok()?,
        u16::from_str_radix(device, 16).ok()?,
    ))
}

fn lookup_pci_name(sysfs: &Sysfs, vendor: u16, device: u16) -> Option<String> {
    PCI_IDS_FILES.iter().find_map(|file| {
        let text = std::fs::read_to_string(sysfs.path(file)).ok()?;
        find_pci_name(&text, vendor, device)
    })
}

/// Finds a device name in the `pci.ids` format: vendor lines start at column 0, their
/// devices follow on lines starting with one tab, subsystems with two tabs.
fn find_pci_name(pci_ids: &str, vendor: u16, device: u16) -> Option<String> {
    let vendor_prefix = format!("{vendor:04x} ");
    let device_prefix = format!("{device:04x} ");
    let mut in_vendor = false;

    for line in pci_ids.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('\t') {
            if in_vendor
                && !rest.starts_with('\t')
                && let Some(name) = rest.strip_prefix(&device_prefix)
            {
                return Some(name.trim().to_owned());
            }
        } else if in_vendor {
            return None;
        } else {
            in_vendor = line.starts_with(&vendor_prefix);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeCard;

    #[test]
    fn card_names() {
        assert!(is_valid_card_name("card0"));
        assert!(is_valid_card_name("card12"));
        assert!(!is_valid_card_name("card"));
        assert!(!is_valid_card_name("card0-DP-1"));
        assert!(!is_valid_card_name("renderD128"));
        assert!(!is_valid_card_name("card1/../../etc"));
        assert!(!is_valid_card_name("../card1"));
    }

    #[test]
    fn pci_ids_lookup() {
        let db = "# comment\n\
                  10de  NVIDIA\n\
                  \t743f  Not this one\n\
                  1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\
                  \t7422  Navi 24 [Radeon PRO W6400]\n\
                  \t743f  Navi 24 [Radeon RX 6400/6500 XT/6500M]\n\
                  \t\t1002 0b0e  Some subsystem\n\
                  1003  Other vendor\n\
                  \t1234  Wrong\n";
        assert_eq!(
            find_pci_name(db, 0x1002, 0x743f).as_deref(),
            Some("Navi 24 [Radeon RX 6400/6500 XT/6500M]")
        );
        assert_eq!(find_pci_name(db, 0x1002, 0x1234), None);
    }

    #[test]
    fn detects_amdgpu_cards_only() {
        let fake = FakeCard::new("card1");
        fake.add_card("card0", "DRIVER=i915\nPCI_ID=8086:46A6\n");
        fake.add_connector("card1-DP-1");

        let cards = detect_cards(&fake.sysfs());
        assert_eq!(cards.len(), 1);
        let card = &cards[0];
        assert_eq!(card.name(), "card1");
        assert_eq!(card.pci_slot(), Some("0000:03:00.0"));
        assert_eq!(card.pci_id(), Some((0x1002, 0x743f)));
        assert_eq!(card.model(), Some("Navi 24 [Radeon RX 6400/6500 XT/6500M]"));
        assert!(card.hwmon_dir().is_some());
    }

    #[test]
    fn open_rejects_bad_names_and_other_drivers() {
        let fake = FakeCard::new("card1");
        fake.add_card("card0", "DRIVER=i915\n");
        let sysfs = fake.sysfs();

        assert!(matches!(
            Card::open(&sysfs, "card1/.."),
            Err(Error::InvalidCardName(_))
        ));
        assert!(matches!(
            Card::open(&sysfs, "card0"),
            Err(Error::NotAmdgpu(_))
        ));
        assert!(matches!(Card::open(&sysfs, "card7"), Err(Error::Io { .. })));
        assert!(Card::open(&sysfs, "card1").is_ok());
    }
}
