use crate::{
    config::Config,
    io::{HwmonEntry, SysfsIo},
    log,
};
use std::{collections::BTreeMap, io, path::PathBuf, sync::Arc, time::Duration};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fault {
    Scan,
    ScanWarnings,
    Missing,
    Temperature,
    TempWarnings,
    Write,
}

#[derive(Default)]
struct LogThrottle {
    last: BTreeMap<Fault, Duration>,
}

impl LogThrottle {
    fn ready(&mut self, key: Fault, now: Duration, interval: Duration) -> bool {
        if self
            .last
            .get(&key)
            .is_some_and(|last| now.saturating_sub(*last) < interval)
        {
            return false;
        }
        self.last.insert(key, now);
        true
    }

    fn recover(&mut self, key: Fault) -> bool {
        self.last.remove(&key).is_some()
    }
}

pub struct FanController {
    config: Config,
    io: Arc<dyn SysfsIo>,
    hwmon_root: PathBuf,
    device: Option<HwmonEntry>,
    reported_device: Option<HwmonEntry>,
    last_pwm: Option<u8>,
    last_temp: Option<f64>,
    logs: LogThrottle,
    wait: Duration,
}

impl FanController {
    pub fn new(config: Config, io: Arc<dyn SysfsIo>, hwmon_root: impl Into<PathBuf>) -> Self {
        Self {
            config,
            io,
            hwmon_root: hwmon_root.into(),
            device: None,
            reported_device: None,
            last_pwm: None,
            last_temp: None,
            logs: LogThrottle::default(),
            wait: Duration::ZERO,
        }
    }

    pub fn wait_duration(&self) -> Duration {
        self.wait
    }

    /// Caller injects monotonic elapsed time. One tick never sleeps.
    pub fn tick(&mut self, now: Duration) -> Result<(), String> {
        self.wait = Duration::from_secs(self.config.poll_interval_seconds);
        if self.device.is_none() {
            self.last_pwm = None;
            self.last_temp = None;
            let _ = self.discover(Some(now));
        }

        let target = match self.read_max_temp() {
            Ok((temp, warnings)) => {
                if self.logs.recover(Fault::Temperature) {
                    log("info", "temperature sensor recovered");
                }
                if warnings.is_empty() {
                    self.logs.recover(Fault::TempWarnings);
                } else {
                    self.warn(Fault::TempWarnings, now, "warn", warnings.join("; "));
                }
                self.target_pwm(temp)
            }
            Err(e) => {
                self.last_temp = None;
                self.logs.recover(Fault::TempWarnings);
                self.warn(
                    Fault::Temperature,
                    now,
                    "warn",
                    format!(
                        "no valid temperature; fail-safe PWM={}: {e}",
                        self.config.fail_safe_pwm
                    ),
                );
                self.config.fail_safe_pwm
            }
        };

        if self.device.is_none() {
            self.wait = Duration::from_secs(self.config.rediscovery_interval_seconds);
            self.warn(
                Fault::Missing,
                now,
                "warn",
                "no PWM device; waiting for rediscovery",
            );
            return Err("no PWM device".into());
        }

        match self.write(target) {
            Ok(()) => {
                if self.logs.recover(Fault::Write) {
                    log("info", "PWM writes recovered");
                }
                Ok(())
            }
            Err(e) => {
                self.warn(Fault::Write, now, "error", &e);
                self.device = None;
                self.last_pwm = None;
                self.last_temp = None;
                self.wait = Duration::from_secs(self.config.disconnected_retry_seconds);
                Err(e)
            }
        }
    }

    pub fn shutdown(&mut self) -> Result<(), String> {
        let Some(value) = self.config.shutdown_pwm else {
            return Ok(());
        };
        if self.device.is_none() {
            self.discover(None)?;
        }
        // Always attempt a fresh shutdown write, even if a prior write used this value.
        self.last_pwm = None;
        self.write(value)
    }

    fn warn(&mut self, key: Fault, now: Duration, level: &str, message: impl std::fmt::Display) {
        if self.logs.ready(
            key,
            now,
            Duration::from_secs(self.config.rediscovery_interval_seconds),
        ) {
            log(level, message);
        }
    }

    fn discover(&mut self, now: Option<Duration>) -> Result<(), String> {
        let scan = match self.io.list_hwmon(&self.hwmon_root) {
            Ok(scan) => {
                if self.logs.recover(Fault::Scan) {
                    log("info", "hwmon scanning recovered");
                }
                scan
            }
            Err(e) => {
                if let Some(now) = now {
                    self.warn(Fault::Scan, now, "warn", &e);
                }
                return Err(e);
            }
        };

        let mut warnings = scan.warnings;
        let selected = scan
            .entries
            .iter()
            .find(|d| d.name == self.config.preferred_hwmon_name)
            .or_else(|| {
                if self.config.allow_pwm_fallback {
                    scan.entries.first()
                } else {
                    None
                }
            })
            .cloned();

        if scan.entries.len() > 1 {
            warnings.push(format!(
                "{} PWM candidates; selected {}",
                scan.entries.len(),
                selected
                    .as_ref()
                    .map_or_else(|| "none".into(), |d| d.pwm.display().to_string())
            ));
        }

        if warnings.is_empty() {
            self.logs.recover(Fault::ScanWarnings);
        } else if let Some(now) = now {
            self.warn(Fault::ScanWarnings, now, "warn", warnings.join("; "));
        } else {
            for warning in warnings {
                log("warn", warning);
            }
        }

        self.device = selected;
        if let Some(device) = &self.device {
            if self.reported_device.as_ref() != Some(device) {
                log(
                    "info",
                    format!(
                        "selected hwmon name={} pwm={}",
                        device.name,
                        device.pwm.display()
                    ),
                );
                if let Some(enable) = &device.pwm_enable {
                    log(
                        "info",
                        format!(
                            "{}={enable} (read-only inspection)",
                            device.pwm.with_file_name("pwm1_enable").display()
                        ),
                    );
                }
                self.reported_device = Some(device.clone());
            }
            if self.logs.recover(Fault::Missing) {
                log("info", "PWM device recovered");
            }
        }
        Ok(())
    }

    fn read_max_temp(&self) -> Result<(f64, Vec<String>), String> {
        let mut errors = Vec::new();
        let mut best: Option<f64> = None;
        for path in &self.config.temp_paths {
            match self.io.read_temp(path) {
                Ok(raw) => {
                    let temp = raw as f64 / 1000.0;
                    if best.is_none_or(|max| temp > max) {
                        best = Some(temp);
                    }
                }
                Err(e) => errors.push(e),
            }
        }
        match best {
            Some(temp) => Ok((temp, errors)),
            None => Err(errors.join("; ")),
        }
    }

    fn target_pwm(&mut self, temp: f64) -> u8 {
        let mut target = calculate_pwm(temp, &self.config);
        if let (Some(prev_pwm), Some(prev_temp)) = (self.last_pwm, self.last_temp) {
            // Keep prev_temp when holding speed so gradual cooling eventually crosses hysteresis.
            if target < prev_pwm && prev_temp - temp < self.config.hysteresis {
                target = prev_pwm;
            } else {
                self.last_temp = Some(temp);
            }
        } else {
            self.last_temp = Some(temp);
        }
        target
    }

    fn write(&mut self, value: u8) -> Result<(), String> {
        let device = self.device.as_ref().ok_or("no PWM device")?;
        match self.io.pwm_exists(&device.pwm) {
            Ok(true) => {}
            Ok(false) => return Err(format!("{} disappeared", device.pwm.display())),
            Err(e) => return Err(Self::write_error(&device.pwm, e)),
        }
        if self.last_pwm == Some(value) {
            return Ok(());
        }
        self.io
            .write_pwm(&device.pwm, value)
            .map_err(|e| Self::write_error(&device.pwm, e))?;
        self.last_pwm = Some(value);
        log("info", format!("PWM {} <- {value}", device.pwm.display()));
        Ok(())
    }

    fn write_error(path: &std::path::Path, e: io::Error) -> String {
        let hint = if e.kind() == io::ErrorKind::PermissionDenied {
            "; service requires write access to sysfs PWM (check root permissions and sandbox)"
        } else {
            ""
        };
        format!("{}: {e}{hint}", path.display())
    }
}

/// Pure interpolation; validated Config is the normal caller contract.
fn calculate_pwm(temp: f64, config: &Config) -> u8 {
    if !temp.is_finite() {
        return config.fail_safe_pwm;
    }
    if temp <= config.temp_min {
        return config.min_pwm;
    }
    if temp >= config.temp_max {
        return config.max_pwm;
    }
    let span = config.temp_max - config.temp_min;
    let ratio = if span.is_finite() {
        (temp - config.temp_min) / span
    } else {
        // Halve before subtraction to keep extreme but finite TOML bounds safe.
        (temp * 0.5 - config.temp_min * 0.5) / (config.temp_max * 0.5 - config.temp_min * 0.5)
    };
    (f64::from(config.min_pwm) + (f64::from(config.max_pwm) - f64::from(config.min_pwm)) * ratio)
        .round()
        .clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extreme_finite_bounds_do_not_overflow() {
        let mut config = Config::parse(include_str!("../config/config.toml")).unwrap();
        config.temp_min = -f64::MAX;
        config.temp_max = f64::MAX;
        config.validate().unwrap();
        assert_eq!(calculate_pwm(0.0, &config), 158);
        assert!((60..=255).contains(&calculate_pwm(f64::MAX * 0.9, &config)));
    }

    #[test]
    fn linear_pwm_boundaries_and_nan() {
        let config = Config::parse(include_str!("../config/config.toml")).unwrap();
        for (temp, pwm) in [
            (0.0, 60),
            (39.0, 60),
            (40.0, 60),
            (57.5, 158),
            (75.0, 255),
            (76.0, 255),
            (100.0, 255),
        ] {
            assert_eq!(calculate_pwm(temp, &config), pwm);
        }
        for n in -1000..2000 {
            let value = calculate_pwm(f64::from(n) / 10.0, &config);
            assert!((60..=255).contains(&value));
        }
        assert_eq!(calculate_pwm(f64::NAN, &config), config.fail_safe_pwm);
    }

    #[test]
    fn throttle_recovers_and_uses_monotonic_time() {
        let mut throttle = LogThrottle::default();
        let interval = Duration::from_secs(10);
        assert!(throttle.ready(Fault::Missing, Duration::ZERO, interval));
        assert!(!throttle.ready(Fault::Missing, Duration::from_secs(2), interval));
        assert!(throttle.ready(Fault::Missing, Duration::from_secs(10), interval));
        assert!(throttle.recover(Fault::Missing));
        assert!(!throttle.recover(Fault::Missing));
        assert!(throttle.ready(Fault::Missing, Duration::from_secs(11), interval));
    }
}
