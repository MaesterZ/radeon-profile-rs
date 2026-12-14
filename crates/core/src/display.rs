//! Display connectors and the monitors plugged into them, read from sysfs.
//!
//! Each connector is a directory such as `/sys/class/drm/card1/card1-DP-1` holding `status`,
//! `enabled`, `dpms`, `modes` and the monitor's `edid`. The C++ version asked the X server
//! (Xrandr) instead, which did not work on Wayland.

use std::path::Path;

use crate::card::Card;
use crate::sysfs::{Sysfs, read_string};

/// Where distributions install the PnP ID database, relative to the root. Same list as the
/// C++ version.
const PNP_IDS_FILES: [&str; 8] = [
    "usr/share/hwdata/pnp.ids",
    "usr/share/misc/pnp.ids",
    "usr/share/libgnome-desktop-3.0/pnp.ids",
    "usr/share/libgnome-desktop/pnp.ids",
    "usr/share/libcinnamon-desktop/pnp.ids",
    "usr/share/libmate-desktop/pnp.ids",
    "usr/share/DisplayCAL/pnp.ids",
    "usr/share/dispcalGUI/pnp.ids",
];

/// `status` of a connector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectorStatus {
    Connected,
    Disconnected,
    Unknown,
}

/// A display output of the card, such as `DP-1` or `HDMI-A-1`.
#[derive(Debug, Clone, PartialEq)]
pub struct Connector {
    /// Name without the card prefix: `DP-1`.
    pub name: String,
    pub status: ConnectorStatus,
    /// The connector drives a CRTC (`enabled`).
    pub enabled: bool,
    /// Display power management state (`dpms`), such as `On` or `Off`.
    pub dpms: Option<String>,
    /// Resolutions the monitor supports, as `WIDTHxHEIGHT`, without duplicates, best first.
    pub modes: Vec<String>,
    /// The connected monitor, when its EDID could be read.
    pub monitor: Option<Monitor>,
}

/// What a monitor's EDID says about it.
#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    /// Three-letter PnP manufacturer ID, such as `DEL`.
    pub manufacturer_id: String,
    /// Manufacturer name from `pnp.ids`, such as `Dell Inc.`.
    pub manufacturer: Option<String>,
    pub product_code: u16,
    /// Model name, such as `DELL U2415`.
    pub name: Option<String>,
    pub serial: Option<String>,
    pub year: Option<u16>,
    /// Visible size, in millimetres.
    pub size_mm: Option<(u32, u32)>,
    /// The preferred (native) mode.
    pub preferred_mode: Option<Timing>,
}

impl Monitor {
    /// Diagonal of the visible area, in inches.
    pub fn diagonal_inches(&self) -> Option<f32> {
        let (w, h) = self.size_mm?;
        Some(((w * w + h * h) as f32).sqrt() / 25.4)
    }

    /// `Dell Inc. DELL U2415`, falling back to the PnP ID and product code.
    pub fn display_name(&self) -> String {
        let vendor = self
            .manufacturer
            .clone()
            .unwrap_or_else(|| self.manufacturer_id.clone());
        match &self.name {
            Some(name) => format!("{vendor} {name}"),
            None => format!("{vendor} {:04x}", self.product_code),
        }
    }
}

/// A detailed timing of the EDID.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timing {
    pub width: u32,
    pub height: u32,
    pub refresh_hz: f32,
    pub interlaced: bool,
}

impl Card {
    /// The card's display connectors, sorted by name. Writeback connectors are skipped.
    pub fn connectors(&self, sysfs: &Sysfs) -> Vec<Connector> {
        let dir = self.device_dir().join("drm").join(self.name());
        let prefix = format!("{}-", self.name());
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Vec::new();
        };

        let mut connectors: Vec<Connector> = entries
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let file_name = entry.file_name().into_string().ok()?;
                let name = file_name.strip_prefix(&prefix)?;
                if name.starts_with("Writeback") {
                    return None;
                }
                Some(read_connector(sysfs, &entry.path(), name))
            })
            .collect();
        connectors.sort_by(|a, b| a.name.cmp(&b.name));
        connectors
    }
}

fn read_connector(sysfs: &Sysfs, dir: &Path, name: &str) -> Connector {
    let status = match read_string(&dir.join("status")).as_deref() {
        Some("connected") => ConnectorStatus::Connected,
        Some("disconnected") => ConnectorStatus::Disconnected,
        _ => ConnectorStatus::Unknown,
    };

    let mut modes: Vec<String> = Vec::new();
    for mode in read_string(&dir.join("modes")).unwrap_or_default().lines() {
        let mode = mode.trim();
        if !mode.is_empty() && !modes.iter().any(|m| m == mode) {
            modes.push(mode.to_owned());
        }
    }

    let monitor = match std::fs::read(dir.join("edid")) {
        Ok(edid) if !edid.is_empty() => {
            let monitor = parse_edid(&edid);
            if monitor.is_none() {
                log::debug!("{}: invalid EDID", dir.display());
            }
            monitor.map(|mut m| {
                m.manufacturer = lookup_pnp_name(sysfs, &m.manufacturer_id);
                m
            })
        }
        _ => None,
    };

    Connector {
        name: name.to_owned(),
        status,
        enabled: read_string(&dir.join("enabled")).as_deref() == Some("enabled"),
        dpms: read_string(&dir.join("dpms")),
        modes,
        monitor,
    }
}

const EDID_HEADER: [u8; 8] = [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00];
const EDID_BLOCK: usize = 128;

/// Parses the base block of an EDID (1.3 or 1.4). `None` when the header or the checksum is
/// wrong. Extension blocks are ignored.
pub fn parse_edid(edid: &[u8]) -> Option<Monitor> {
    let block = edid.get(..EDID_BLOCK)?;
    if block[..8] != EDID_HEADER || block.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)) != 0 {
        return None;
    }

    // Manufacturer: three 5-bit letters, big-endian, 1 = 'A'.
    let id = u16::from_be_bytes([block[8], block[9]]);
    let manufacturer_id: String = [10, 5, 0]
        .iter()
        .map(|shift| {
            let letter = ((id >> shift) & 0x1f) as u8;
            if (1..=26).contains(&letter) {
                char::from(b'A' + letter - 1)
            } else {
                '?'
            }
        })
        .collect();

    let serial_number = u32::from_le_bytes([block[12], block[13], block[14], block[15]]);
    // Byte 16 is the week, or 0xff when byte 17 is a model year.
    let year = (block[17] != 0).then(|| 1990 + u16::from(block[17]));

    let mut monitor = Monitor {
        manufacturer_id,
        manufacturer: None,
        product_code: u16::from_le_bytes([block[10], block[11]]),
        name: None,
        serial: (serial_number != 0).then(|| serial_number.to_string()),
        year,
        size_mm: (block[21] != 0 && block[22] != 0)
            .then(|| (u32::from(block[21]) * 10, u32::from(block[22]) * 10)),
        preferred_mode: None,
    };

    for descriptor in block[54..126].as_chunks::<18>().0 {
        if descriptor[0] != 0 || descriptor[1] != 0 {
            // Detailed timing; the first one is the preferred mode.
            if monitor.preferred_mode.is_none() {
                let (timing, size) = parse_detailed_timing(descriptor);
                monitor.preferred_mode = timing;
                if size.is_some() {
                    monitor.size_mm = size;
                }
            }
            continue;
        }
        let text = || descriptor_text(&descriptor[5..18]);
        match descriptor[3] {
            0xfc => monitor.name = text(),
            0xff => monitor.serial = text().or(monitor.serial.take()),
            _ => {}
        }
    }

    Some(monitor)
}

/// A detailed timing descriptor: the mode and the image size in millimetres.
fn parse_detailed_timing(d: &[u8]) -> (Option<Timing>, Option<(u32, u32)>) {
    let high = |byte: u8, shift: u32| u32::from(byte >> shift & 0x0f) << 8;
    let pixel_clock_hz = u64::from(u16::from_le_bytes([d[0], d[1]])) * 10_000;
    let width = u32::from(d[2]) | high(d[4], 4);
    let h_blank = u32::from(d[3]) | high(d[4], 0);
    let height = u32::from(d[5]) | high(d[7], 4);
    let v_blank = u32::from(d[6]) | high(d[7], 0);
    let width_mm = u32::from(d[12]) | high(d[14], 4);
    let height_mm = u32::from(d[13]) | high(d[14], 0);
    let interlaced = d[17] & 0x80 != 0;

    let total = u64::from(width + h_blank) * u64::from(height + v_blank);
    let timing = (width > 0 && height > 0 && total > 0).then(|| Timing {
        width,
        height: if interlaced { height * 2 } else { height },
        refresh_hz: (pixel_clock_hz as f64 / total as f64 * if interlaced { 2.0 } else { 1.0 })
            as f32,
        interlaced,
    });
    let size = (width_mm > 0 && height_mm > 0).then_some((width_mm, height_mm));
    (timing, size)
}

/// Text of a display descriptor: up to 13 bytes, ended by a line feed and padded with spaces.
fn descriptor_text(bytes: &[u8]) -> Option<String> {
    let end = bytes
        .iter()
        .position(|&b| b == b'\n')
        .unwrap_or(bytes.len());
    let text: String = bytes[..end]
        .iter()
        .map(|&b| {
            if b.is_ascii_graphic() || b == b' ' {
                char::from(b)
            } else {
                '?'
            }
        })
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn lookup_pnp_name(sysfs: &Sysfs, id: &str) -> Option<String> {
    PNP_IDS_FILES.iter().find_map(|file| {
        let text = std::fs::read_to_string(sysfs.path(file)).ok()?;
        find_pnp_name(&text, id)
    })
}

/// `pnp.ids` lines are `DEL<tab>Dell Inc.`.
fn find_pnp_name(pnp_ids: &str, id: &str) -> Option<String> {
    pnp_ids.lines().find_map(|line| {
        let (key, name) = line.split_once('\t')?;
        (key == id).then(|| name.trim().to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{FakeCard, fake_edid};

    #[test]
    fn edid_of_a_dell_u2415() {
        let m = parse_edid(&fake_edid()).unwrap();
        assert_eq!(m.manufacturer_id, "DEL");
        assert_eq!(m.product_code, 0xa0b8);
        assert_eq!(m.name.as_deref(), Some("DELL U2415"));
        assert_eq!(m.serial.as_deref(), Some("TESTSERIAL01"));
        assert_eq!(m.year, Some(2017));
        assert_eq!(m.size_mm, Some((518, 324)));
        let mode = m.preferred_mode.unwrap();
        assert_eq!(
            (mode.width, mode.height, mode.interlaced),
            (1920, 1200, false)
        );
        assert!(
            (mode.refresh_hz - 59.95).abs() < 0.01,
            "{}",
            mode.refresh_hz
        );
        assert_eq!(m.diagonal_inches().map(f32::round), Some(24.0));
        assert_eq!(m.display_name(), "DEL DELL U2415");
    }

    #[test]
    fn invalid_edids() {
        let good = fake_edid();
        assert!(parse_edid(&good[..127]).is_none());

        let mut bad_checksum = good.clone();
        bad_checksum[127] = bad_checksum[127].wrapping_add(1);
        assert!(parse_edid(&bad_checksum).is_none());

        let mut bad_header = good;
        bad_header[0] = 1;
        assert!(parse_edid(&bad_header).is_none());
    }

    #[test]
    fn pnp_ids() {
        let db = "# comment\nDEK\tDelta Kogyo\nDEL\tDell Inc.\n";
        assert_eq!(find_pnp_name(db, "DEL").as_deref(), Some("Dell Inc."));
        assert_eq!(find_pnp_name(db, "SAM"), None);
    }

    #[test]
    fn connectors() {
        let fake = FakeCard::new("card1");
        fake.write("usr/share/hwdata/pnp.ids", "DEL\tDell Inc.\n");
        fake.add_display(
            "DP-2",
            "connected",
            "1920x1200\n1920x1080\n1920x1080\n",
            &fake_edid(),
        );
        fake.add_display("DP-1", "disconnected", "", &[]);
        fake.add_display("Writeback-1", "unknown", "", &[]);

        let card = Card::open(&fake.sysfs(), "card1").unwrap();
        let connectors = card.connectors(&fake.sysfs());
        let names: Vec<_> = connectors.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["DP-1", "DP-2"]);

        assert_eq!(connectors[0].status, ConnectorStatus::Disconnected);
        assert!(connectors[0].monitor.is_none());
        assert!(!connectors[0].enabled);

        let dp2 = &connectors[1];
        assert_eq!(dp2.status, ConnectorStatus::Connected);
        assert!(dp2.enabled);
        assert_eq!(dp2.dpms.as_deref(), Some("On"));
        assert_eq!(dp2.modes, ["1920x1200", "1920x1080"]);
        let monitor = dp2.monitor.as_ref().unwrap();
        assert_eq!(monitor.display_name(), "Dell Inc. DELL U2415");
    }
}
