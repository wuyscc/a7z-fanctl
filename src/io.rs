use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

pub const DEFAULT_HWMON_ROOT: &str = "/sys/class/hwmon";
pub const MIN_TEMP_MILLIDEGREES: i64 = -40_000;
pub const MAX_TEMP_MILLIDEGREES: i64 = 150_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HwmonEntry {
    pub name: String,
    pub pwm: PathBuf,
    pub pwm_enable: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct HwmonScan {
    pub entries: Vec<HwmonEntry>,
    pub warnings: Vec<String>,
}

/// Seam for sysfs interactions. Never creates PWM nodes.
pub trait SysfsIo: Send + Sync {
    fn list_hwmon(&self, root: &Path) -> Result<HwmonScan, String>;
    fn read_temp(&self, path: &Path) -> Result<i64, String>;
    fn pwm_exists(&self, path: &Path) -> Result<bool, String>;
    fn write_pwm(&self, path: &Path, value: u8) -> Result<(), String>;
}

pub struct RealIo;

impl SysfsIo for RealIo {
    fn list_hwmon(&self, root: &Path) -> Result<HwmonScan, String> {
        let mut paths = fs::read_dir(root)
            .map_err(|e| format!("{}: {e}", root.display()))?
            .map(|e| e.map(|e| e.path()))
            .collect::<io::Result<Vec<_>>>()
            .map_err(|e| format!("{}: {e}", root.display()))?;
        paths.sort();

        let mut scan = HwmonScan::default();
        for path in paths {
            if !path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with("hwmon"))
            {
                continue;
            }
            let pwm = path.join("pwm1");
            match pwm.try_exists() {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => {
                    scan.warnings.push(format!("{}: {e}", pwm.display()));
                    continue;
                }
            }
            let name_path = path.join("name");
            let name = match fs::read_to_string(&name_path) {
                Ok(s) => s.trim().to_owned(),
                Err(e) => {
                    scan.warnings.push(format!("{}: {e}", name_path.display()));
                    "<unknown>".into()
                }
            };
            let enable_path = path.join("pwm1_enable");
            let pwm_enable = match fs::read_to_string(&enable_path) {
                Ok(s) => Some(s.trim().to_owned()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => {
                    scan.warnings
                        .push(format!("{}: {e}", enable_path.display()));
                    None
                }
            };
            scan.entries.push(HwmonEntry {
                name,
                pwm,
                pwm_enable,
            });
        }
        Ok(scan)
    }

    fn read_temp(&self, path: &Path) -> Result<i64, String> {
        let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        match text.trim().parse::<i64>() {
            Ok(raw) if (MIN_TEMP_MILLIDEGREES..=MAX_TEMP_MILLIDEGREES).contains(&raw) => Ok(raw),
            _ => Err(format!(
                "{}: invalid millidegree temperature",
                path.display()
            )),
        }
    }

    fn pwm_exists(&self, path: &Path) -> Result<bool, String> {
        path.try_exists().map_err(|e| pwm_io_error(path, e))
    }

    fn write_pwm(&self, path: &Path, value: u8) -> Result<(), String> {
        // No create: a hot-unplug race must never create a fake control file.
        let mut file = OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path)
            .map_err(|e| pwm_io_error(path, e))?;
        write_pwm_message(&mut file, value).map_err(|e| pwm_io_error(path, e))
    }
}

fn pwm_io_error(path: &Path, e: io::Error) -> String {
    let hint = if e.kind() == io::ErrorKind::PermissionDenied {
        "; service requires write access to sysfs PWM (check root permissions and sandbox)"
    } else {
        ""
    };
    format!("{}: {e}{hint}", path.display())
}

// sysfs invokes store() once per write(2), not once per formatted message.
// Never send a trailing fragment as a second attribute update.
fn write_pwm_message(writer: &mut impl Write, value: u8) -> io::Result<()> {
    let payload = format!("{value}\n");
    let written = writer.write(payload.as_bytes())?;
    if written != payload.len() {
        return Err(io::Error::new(
            io::ErrorKind::WriteZero,
            format!(
                "short PWM attribute write: {written}/{} bytes",
                payload.len()
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct SysfsStore {
        calls: usize,
        value: Option<u8>,
    }
    impl Write for SysfsStore {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.calls += 1;
            let text = std::str::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidInput)?;
            // Each syscall must be one complete, valid attribute update.
            let value = text
                .strip_suffix('\n')
                .ok_or(io::ErrorKind::InvalidInput)?
                .parse::<u8>()
                .map_err(|_| io::ErrorKind::InvalidInput)?;
            self.value = Some(value);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn pwm_is_a_single_complete_sysfs_store() {
        for value in [0, 60, 128, 255] {
            let mut store = SysfsStore::default();
            write_pwm_message(&mut store, value).unwrap();
            assert_eq!(store.calls, 1);
            assert_eq!(store.value, Some(value));
        }
    }
    #[test]
    fn short_store_does_not_write_a_trailing_fragment() {
        struct ShortStore {
            calls: usize,
        }
        impl Write for ShortStore {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.calls += 1;
                Ok(bytes.len() - 1)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut store = ShortStore { calls: 0 };
        assert_eq!(
            write_pwm_message(&mut store, 128).unwrap_err().kind(),
            io::ErrorKind::WriteZero
        );
        assert_eq!(store.calls, 1);
    }

    #[test]
    fn permission_denied_error_includes_hint() {
        let msg = pwm_io_error(
            Path::new("/sys/class/hwmon/hwmon0/pwm1"),
            io::Error::from(io::ErrorKind::PermissionDenied),
        );
        assert!(msg.contains("requires write access"));
        let other = pwm_io_error(
            Path::new("/sys/class/hwmon/hwmon0/pwm1"),
            io::Error::from(io::ErrorKind::NotFound),
        );
        assert!(!other.contains("requires write access"));
    }
}
