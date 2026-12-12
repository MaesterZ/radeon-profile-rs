//! A fake sysfs tree for tests: an RX 6500 XT (`card1`) with its hwmon directory.
//!
//! Only compiled for tests and with the `test-support` feature.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use crate::Sysfs;

const DEVICE: &str = "sys/devices/pci0000:00/0000:00:01.0/0000:03:00.0";

pub const PP_POWER_PROFILE_MODE: &str = "\
PROFILE_INDEX(NAME) CLOCK_TYPE(NAME) FPS MinActiveFreqType MinActiveFreq BoosterFreqType BoosterFreq PD_Data_limit_c PD_Data_error_coeff PD_Data_error_rate_coeff
 0 BOOTUP_DEFAULT*:
                        0(       GFXCLK)       0       5       1       0       4     800 4587520  -65536       0
                        1(       SOCCLK)       0       5       1       0       1       0 3276800   -6553   -6553
 1 3D_FULL_SCREEN :
                        0(       GFXCLK)       0       5       1       0       4     650 4587520   -3277   -6553
 2   POWER_SAVING :
                        0(       GFXCLK)       0       5       0       0       0       0 4587520   -3277   -6553
 3          VIDEO :
                        0(       GFXCLK)       0       5       1       0       1       0 4587520  -65536       0
 4             VR :
                        0(       GFXCLK)       0       5       4       0       4     800 4587520  -65536       0
 5        COMPUTE :
                        0(       GFXCLK)       0       5       0       0       0       0 3932160  -32768   -6553
 6         CUSTOM :
                        0(       GFXCLK)       0       5       0       0       0       0       0       0       0
";

/// A temporary root holding one amdgpu card. Removed when dropped.
pub struct FakeCard {
    dir: TempDir,
    name: String,
}

impl FakeCard {
    /// An idle RX 6500 XT named `name`, with fan in automatic mode.
    pub fn new(name: &str) -> Self {
        let fake = Self {
            dir: TempDir::new().unwrap(),
            name: name.to_owned(),
        };

        fake.write(
            "usr/share/hwdata/pci.ids",
            "1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\
             \t743f  Navi 24 [Radeon RX 6400/6500 XT/6500M]\n",
        );

        let device = fake.device_dir();
        fs::create_dir_all(&device).unwrap();
        fs::create_dir_all(fake.root().join("sys/class/drm")).unwrap();
        fs::create_dir_all(fake.root().join("sys/class/drm").join(name)).unwrap();
        std::os::unix::fs::symlink(&device, fake.drm_dir(name).join("device")).unwrap();

        for (file, value) in [
            (
                "uevent",
                "DRIVER=amdgpu\nPCI_ID=1002:743F\nPCI_SLOT_NAME=0000:03:00.0\n",
            ),
            ("gpu_busy_percent", "12\n"),
            ("mem_info_vram_used", "536870912\n"),
            ("mem_info_vram_total", "4294967296\n"),
            ("power_dpm_force_performance_level", "auto\n"),
            ("pp_dpm_sclk", "0: 500Mhz\n1: 2815Mhz *\n"),
            ("pp_dpm_mclk", "0: 96Mhz\n1: 456Mhz\n2: 1124Mhz *\n"),
            ("pp_power_profile_mode", PP_POWER_PROFILE_MODE),
        ] {
            fake.set_device(file, value);
        }

        for (file, value) in [
            ("name", "amdgpu\n"),
            ("temp1_input", "45000\n"),
            ("temp1_label", "edge\n"),
            ("temp1_crit", "100000\n"),
            ("temp2_input", "50000\n"),
            ("temp2_label", "junction\n"),
            ("temp3_input", "48000\n"),
            ("temp3_label", "mem\n"),
            ("fan1_input", "1200\n"),
            ("pwm1", "89\n"),
            ("pwm1_enable", "2\n"),
            ("pwm1_max", "255\n"),
            ("power1_average", "20000000\n"),
            ("power1_cap", "90000000\n"),
            ("power1_cap_min", "0\n"),
            ("power1_cap_max", "107000000\n"),
            ("power1_cap_default", "90000000\n"),
            ("freq1_input", "2815000000\n"),
            ("freq2_input", "1124000000\n"),
            ("in0_input", "1050\n"),
        ] {
            fake.set_hwmon(file, value);
        }

        fake
    }

    pub fn sysfs(&self) -> Sysfs {
        Sysfs::new(self.root())
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn device_dir(&self) -> PathBuf {
        self.root().join(DEVICE)
    }

    pub fn hwmon_dir(&self) -> PathBuf {
        self.device_dir().join("hwmon/hwmon3")
    }

    fn drm_dir(&self, name: &str) -> PathBuf {
        self.root().join("sys/class/drm").join(name)
    }

    /// Writes a file relative to the root, creating its parent directories.
    pub fn write(&self, relative: &str, contents: &str) {
        let path = self.root().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    pub fn set_device(&self, file: &str, contents: &str) {
        fs::write(self.device_dir().join(file), contents).unwrap();
    }

    pub fn set_hwmon(&self, file: &str, contents: &str) {
        fs::create_dir_all(self.hwmon_dir()).unwrap();
        fs::write(self.hwmon_dir().join(file), contents).unwrap();
    }

    pub fn device(&self, file: &str) -> String {
        fs::read_to_string(self.device_dir().join(file)).unwrap()
    }

    pub fn hwmon(&self, file: &str) -> String {
        fs::read_to_string(self.hwmon_dir().join(file)).unwrap()
    }

    pub fn remove_hwmon(&self, file: &str) {
        fs::remove_file(self.hwmon_dir().join(file)).unwrap();
    }

    /// Adds another card with its own device directory and `uevent`.
    pub fn add_card(&self, name: &str, uevent: &str) {
        let device = self.root().join("sys/devices/other").join(name);
        fs::create_dir_all(&device).unwrap();
        fs::write(device.join("uevent"), uevent).unwrap();
        fs::create_dir_all(self.drm_dir(name)).unwrap();
        std::os::unix::fs::symlink(&device, self.drm_dir(name).join("device")).unwrap();
    }

    /// Adds a connector directory such as `card1-DP-1`, which is not a card.
    pub fn add_connector(&self, name: &str) {
        fs::create_dir_all(self.drm_dir(name)).unwrap();
    }
}
