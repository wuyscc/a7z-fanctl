use a7z_fanctl::{
    cli::{self, Action},
    config::Config,
    controller::FanController,
    io::{HwmonEntry, HwmonScan, RealIo, SysfsIo},
    service,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

fn base_config() -> Config {
    let mut config = Config::parse(include_str!("../config/config.toml")).unwrap();
    config.temp_paths = vec![PathBuf::from("/temp/a")];
    config
}

#[derive(Default)]
struct FakeState {
    scan_error: Option<String>,
    devices: Vec<HwmonEntry>,
    missing_pwm: BTreeSet<PathBuf>,
    temps: BTreeMap<PathBuf, Result<i64, String>>,
    writes: Vec<(PathBuf, u8)>,
    deny_write: bool,
}

#[derive(Default)]
struct FakeSysfs {
    state: Mutex<FakeState>,
}

impl FakeSysfs {
    fn add_device(&self, name: &str, pwm: &str, pwm_enable: Option<&str>) -> PathBuf {
        let path = PathBuf::from(pwm);
        let mut s = self.state.lock().unwrap();
        s.missing_pwm.remove(&path);
        s.devices.push(HwmonEntry {
            name: name.into(),
            pwm: path.clone(),
            pwm_enable: pwm_enable.map(str::to_owned),
        });
        path
    }

    fn set_temp(&self, path: &str, value: Result<i64, &str>) {
        self.state
            .lock()
            .unwrap()
            .temps
            .insert(path.into(), value.map_err(str::to_owned));
    }

    fn remove_pwm(&self, pwm: &Path) {
        self.state.lock().unwrap().missing_pwm.insert(pwm.into());
    }

    fn restore_pwm(&self, pwm: &Path) {
        self.state.lock().unwrap().missing_pwm.remove(pwm);
    }

    fn writes(&self) -> Vec<(PathBuf, u8)> {
        self.state.lock().unwrap().writes.clone()
    }
}

impl SysfsIo for FakeSysfs {
    fn list_hwmon(&self, _root: &Path) -> Result<HwmonScan, String> {
        let s = self.state.lock().unwrap();
        if let Some(err) = &s.scan_error {
            return Err(err.clone());
        }
        let entries = s
            .devices
            .iter()
            .filter(|d| !s.missing_pwm.contains(&d.pwm))
            .cloned()
            .collect();
        Ok(HwmonScan {
            entries,
            warnings: Vec::new(),
        })
    }

    fn read_temp(&self, path: &Path) -> Result<i64, String> {
        self.state
            .lock()
            .unwrap()
            .temps
            .get(path)
            .cloned()
            .unwrap_or_else(|| Err(format!("{}: not found", path.display())))
    }

    fn pwm_exists(&self, path: &Path) -> Result<bool, String> {
        Ok(!self.state.lock().unwrap().missing_pwm.contains(path))
    }

    fn write_pwm(&self, path: &Path, value: u8) -> Result<(), String> {
        let mut s = self.state.lock().unwrap();
        if s.deny_write {
            return Err(format!("{}: permission denied", path.display()));
        }
        if s.missing_pwm.contains(path) {
            return Err(format!("{}: not found", path.display()));
        }
        s.writes.push((path.into(), value));
        Ok(())
    }
}

#[test]
fn invalid_configurations() {
    let text = include_str!("../config/config.toml");
    for (from, to) in [
        ("temp_min = 40.0", "temp_min = 75.0"),
        ("temp_max = 75.0", "temp_max = nan"),
        ("min_pwm = 60", "min_pwm = 256"),
        ("max_pwm = 255", "max_pwm = -1"),
        ("fail_safe_pwm = 255", "fail_safe_pwm = 999"),
        ("shutdown_pwm = 255", "shutdown_pwm = null"),
        ("shutdown_pwm = 255", "shutdown_pwm = 256"),
        ("poll_interval_seconds = 2", "poll_interval_seconds = 0"),
        (
            "rediscovery_interval_seconds = 10",
            "rediscovery_interval_seconds = 0",
        ),
        (
            "disconnected_retry_seconds = 5",
            "disconnected_retry_seconds = 0",
        ),
        ("max_pwm = 255", "max_pwm = 1"),
        (
            "preferred_hwmon_name = \"pwmfan\"",
            "preferred_hwmon_name = \" pwmfan \"",
        ),
    ] {
        assert!(Config::parse(&text.replace(from, to)).is_err(), "{to}");
    }
    assert!(Config::parse(&(text.to_owned() + "\nhysteresis = -1.0\n")).is_err());
    assert!(Config::parse(&(text.to_owned() + "\nhysteresis = nan\n")).is_err());
    assert_eq!(Config::parse(text).unwrap().hysteresis, 0.0);
    assert_eq!(
        Config::parse(&(text.to_owned() + "\nhysteresis = 2.5\n"))
            .unwrap()
            .hysteresis,
        2.5
    );
    assert!(Config::parse(&(text.to_owned() + "\nunknown = true\n")).is_err());
    assert!(Config::parse(&text.replace("min_pwm = 60", "")).is_err());
    assert!(Config::parse(&text.replace("shutdown_pwm = 255", ""))
        .unwrap()
        .shutdown_pwm
        .is_none());
    let mut c = base_config();
    c.temp_paths.clear();
    assert!(c.validate().is_err());
    c = base_config();
    c.temp_paths = vec!["relative".into()];
    assert!(c.validate().is_err());
    let error = Config::load(Path::new("/nonexistent-cubie-config")).unwrap_err();
    assert!(error.contains("/nonexistent-cubie-config"));
}

#[test]
fn real_io_reads_sysfs_layout_and_never_creates_pwm() {
    let dir = tempfile::tempdir().unwrap();
    let hwmon = dir.path().join("hwmon");
    let dev = hwmon.join("hwmon0");
    fs::create_dir_all(&dev).unwrap();
    fs::write(dev.join("name"), "pwmfan\n").unwrap();
    fs::write(dev.join("pwm1"), "0\n").unwrap();
    fs::write(dev.join("pwm1_enable"), "2\n").unwrap();

    // Non-hwmon entries and dirs without pwm1 are ignored.
    fs::create_dir(hwmon.join("other")).unwrap();
    fs::create_dir(hwmon.join("hwmon1")).unwrap();
    fs::write(hwmon.join("hwmon1/name"), "thermal\n").unwrap();

    let scan = RealIo.list_hwmon(&hwmon).unwrap();
    assert_eq!(scan.entries.len(), 1);
    assert_eq!(scan.entries[0].name, "pwmfan");
    assert_eq!(scan.entries[0].pwm, dev.join("pwm1"));
    assert_eq!(scan.entries[0].pwm_enable.as_deref(), Some("2"));
    assert!(scan.warnings.is_empty());

    let temp = dir.path().join("temp");
    fs::write(&temp, "55000\n").unwrap();
    assert_eq!(RealIo.read_temp(&temp).unwrap(), 55_000);
    for invalid in [
        "nan",
        "55000.1",
        "150001",
        "-40001",
        "",
        "9223372036854775808",
    ] {
        fs::write(&temp, invalid).unwrap();
        assert!(RealIo.read_temp(&temp).is_err(), "{invalid}");
    }

    let pwm = dev.join("pwm1");
    RealIo.write_pwm(&pwm, 128).unwrap();
    assert_eq!(fs::read_to_string(&pwm).unwrap(), "128\n");
    fs::remove_file(&pwm).unwrap();
    assert!(RealIo.write_pwm(&pwm, 100).is_err());
    assert!(!pwm.exists());
}

#[test]
fn discovery_preference_max_temp_and_no_fallback() {
    let mut cfg = base_config();
    cfg.temp_paths = vec!["/temp/a".into(), "/temp/b".into()];
    let io = Arc::new(FakeSysfs::default());
    let fallback = io.add_device("other", "/hwmon/hwmon1/pwm1", None);
    io.set_temp("/temp/a", Ok(40_000));
    io.set_temp("/temp/b", Ok(55_000));

    // Default config disallows fallback to unrelated PWM devices.
    let mut ctl = FanController::new(cfg, io.clone(), "/hwmon").unwrap();
    assert!(ctl.tick(Duration::ZERO).is_err());
    assert!(io.writes().is_empty());

    let preferred = io.add_device("pwmfan", "/hwmon/hwmon9/pwm1", Some("2"));
    ctl.tick(Duration::from_secs(10)).unwrap();
    // Uses hottest sensor (55°C -> PWM 144) on preferred device only.
    assert_eq!(io.writes(), vec![(preferred.clone(), 144)]);
    assert_ne!(preferred, fallback);

    // One broken sensor falls back to remaining valid sensor.
    io.set_temp("/temp/b", Err("sensor fault"));
    ctl.tick(Duration::from_secs(12)).unwrap();
    assert_eq!(io.writes().last(), Some(&(preferred, 60)));
}

#[test]
fn controller_rejects_invalid_config() {
    let mut cfg = base_config();
    cfg.temp_min = cfg.temp_max;
    let io = Arc::new(FakeSysfs::default());
    assert!(FanController::new(cfg, io, "/hwmon").is_err());
}

#[test]
fn deduplication_disappearance_and_rediscovery() {
    let io = Arc::new(FakeSysfs::default());
    let first = io.add_device("pwmfan", "/hwmon/hwmon0/pwm1", None);
    io.set_temp("/temp/a", Ok(55_000));
    let mut ctl = FanController::new(base_config(), io.clone(), "/hwmon").unwrap();

    ctl.tick(Duration::ZERO).unwrap();
    ctl.tick(Duration::from_secs(2)).unwrap();
    assert_eq!(io.writes().len(), 1);

    io.remove_pwm(&first);
    assert!(ctl.tick(Duration::from_secs(4)).is_err());
    assert_eq!(ctl.wait_duration(), Duration::from_secs(5));

    let second = io.add_device("pwmfan", "/hwmon/hwmon2/pwm1", None);
    ctl.tick(Duration::from_secs(9)).unwrap();
    assert_eq!(io.writes().last(), Some(&(second.clone(), 144)));

    io.remove_pwm(&second);
    ctl.tick(Duration::from_secs(11)).unwrap_err();
    io.restore_pwm(&second);
    ctl.tick(Duration::from_secs(16)).unwrap();
    assert_eq!(io.writes().len(), 3);
}

#[test]
fn fail_safe_permission_recovery_and_shutdown() {
    let io = Arc::new(FakeSysfs::default());
    let pwm = io.add_device("pwmfan", "/hwmon/hwmon0/pwm1", Some("2"));
    io.set_temp("/temp/a", Ok(55_000));
    let mut ctl = FanController::new(base_config(), io.clone(), "/hwmon").unwrap();

    io.state.lock().unwrap().deny_write = true;
    let err = ctl.tick(Duration::ZERO).unwrap_err();
    assert!(err.contains("permission denied"));

    io.state.lock().unwrap().deny_write = false;
    ctl.tick(Duration::from_secs(5)).unwrap();

    io.set_temp("/temp/a", Err("unplugged"));
    ctl.tick(Duration::from_secs(7)).unwrap();
    assert_eq!(io.writes().last(), Some(&(pwm.clone(), 255)));

    ctl.shutdown().unwrap();
    assert_eq!(io.writes().len(), 3);

    let mut no_shutdown = base_config();
    no_shutdown.shutdown_pwm = None;
    let mut ctl2 = FanController::new(no_shutdown, io.clone(), "/hwmon").unwrap();
    ctl2.shutdown().unwrap();
    assert_eq!(io.writes().len(), 3);
}

#[test]
fn hysteresis_holds_speed_on_small_cooldown() {
    let mut cfg = base_config();
    cfg.hysteresis = 2.0;
    let io = Arc::new(FakeSysfs::default());
    let pwm = io.add_device("pwmfan", "/hwmon/hwmon0/pwm1", None);
    let mut ctl = FanController::new(cfg, io.clone(), "/hwmon").unwrap();

    io.set_temp("/temp/a", Ok(60_000));
    ctl.tick(Duration::ZERO).unwrap();
    assert_eq!(io.writes().len(), 1);
    let high = io.writes()[0].1;

    // Small drop below hysteresis threshold keeps previous speed.
    io.set_temp("/temp/a", Ok(59_000));
    ctl.tick(Duration::from_secs(2)).unwrap();
    assert_eq!(io.writes().len(), 1);

    // Heating up responds immediately.
    io.set_temp("/temp/a", Ok(62_000));
    ctl.tick(Duration::from_secs(4)).unwrap();
    assert_eq!(io.writes().len(), 2);
    assert!(io.writes()[1].1 > high);

    // Drop reaching hysteresis threshold lowers speed.
    io.set_temp("/temp/a", Ok(60_000));
    ctl.tick(Duration::from_secs(6)).unwrap();
    assert_eq!(io.writes().len(), 3);
    assert_eq!(io.writes()[2], (pwm, high));
}

#[test]
fn scan_error_and_shutdown_rescan() {
    let io = Arc::new(FakeSysfs::default());
    io.state.lock().unwrap().scan_error = Some("missing hwmon".into());
    let mut ctl = FanController::new(base_config(), io.clone(), "/hwmon").unwrap();
    assert!(ctl.tick(Duration::ZERO).is_err());

    io.state.lock().unwrap().scan_error = None;
    let pwm = io.add_device("pwmfan", "/hwmon/hwmon0/pwm1", None);
    ctl.shutdown().unwrap();
    assert_eq!(io.writes(), vec![(pwm, 255)]);
}

#[test]
fn loop_once_missing_device_and_stop_signal_in_process() {
    // --once with no device fails immediately without spawning threads.
    let empty_io = Arc::new(FakeSysfs::default());
    let ctl = FanController::new(base_config(), empty_io, "/hwmon").unwrap();
    let err = service::run_once(ctl).unwrap_err();
    assert!(err.contains("no PWM device"));

    // --once with device writes PWM and preserves it (no shutdown write).
    let once_io = Arc::new(FakeSysfs::default());
    let pwm = once_io.add_device("pwmfan", "/hwmon/hwmon0/pwm1", None);
    once_io.set_temp("/temp/a", Ok(55_000));
    let ctl = FanController::new(base_config(), once_io.clone(), "/hwmon").unwrap();
    service::run_once(ctl).unwrap();
    assert_eq!(once_io.writes(), vec![(pwm, 144)]);

    // Long poll interval is interrupted immediately by stop signal and writes shutdown_pwm.
    let mut cfg = base_config();
    cfg.poll_interval_seconds = 60;
    cfg.shutdown_pwm = Some(240);
    let io = Arc::new(FakeSysfs::default());
    let pwm = io.add_device("pwmfan", "/hwmon/hwmon0/pwm1", None);
    io.set_temp("/temp/a", Ok(55_000));
    let ctl = FanController::new(cfg, io.clone(), "/hwmon").unwrap();
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || service::run_with_stop(ctl, &rx));
    let deadline = Instant::now() + Duration::from_secs(2);
    while io.writes().is_empty() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(io.writes(), vec![(pwm.clone(), 144)]);
    tx.send(15).unwrap();
    handle.join().unwrap().unwrap();
    assert_eq!(io.writes(), vec![(pwm.clone(), 144), (pwm, 240)]);
}

#[test]
fn cli_parsing_and_binary_flags() {
    let args = |items: &[&str]| {
        items
            .iter()
            .map(|s| OsString::from(*s))
            .collect::<Vec<OsString>>()
    };
    assert_eq!(cli::parse_args(args(&["--help"])).unwrap(), Action::Help);
    assert_eq!(
        cli::parse_args(args(&["--version"])).unwrap(),
        Action::Version
    );
    assert_eq!(
        cli::parse_args(args(&["--check-config", "--config", "/x.toml"])).unwrap(),
        Action::CheckConfig(PathBuf::from("/x.toml"))
    );
    assert_eq!(
        cli::parse_args(args(&["--once", "--config", "/x.toml"])).unwrap(),
        Action::Run {
            config: PathBuf::from("/x.toml"),
            once: true
        }
    );
    for invalid in [
        &["--bad"][..],
        &["--config"][..],
        &["--once", "--check-config"][..],
        &["--version", "--once"][..],
    ] {
        assert!(cli::parse_args(args(invalid)).is_err(), "{invalid:?}");
    }

    let binary = env!("CARGO_BIN_EXE_a7z-fanctl");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, include_str!("../config/config.toml")).unwrap();
    for option in ["--help", "--version"] {
        let output = Command::new(binary).arg(option).output().unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            text.lines().next(),
            Some(concat!(
                env!("CARGO_PKG_NAME"),
                " ",
                env!("CARGO_PKG_VERSION")
            ))
        );
    }
    assert!(Command::new(binary)
        .args(["--check-config", "--config"])
        .arg(&path)
        .output()
        .unwrap()
        .status
        .success());
    fs::write(&path, "invalid").unwrap();
    assert!(!Command::new(binary)
        .args(["--check-config", "--config"])
        .arg(&path)
        .output()
        .unwrap()
        .status
        .success());
}
