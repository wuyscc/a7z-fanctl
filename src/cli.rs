use std::{ffi::OsString, path::PathBuf};

use crate::config::DEFAULT_CONFIG;

const VERSION: &str = concat!(env!("CARGO_PKG_NAME"), " ", env!("CARGO_PKG_VERSION"));
const HELP: &str = "Usage: a7z-fanctl [--config PATH] [--check-config | --once]\n  --config PATH    Configuration (default /etc/a7z-fanctl/config.toml)\n  --check-config   Validate without hardware access\n  --once           One control cycle; keep resulting PWM\n  --help           Show help\n  --version        Show version";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Help,
    Version,
    CheckConfig(PathBuf),
    Run { config: PathBuf, once: bool },
}

enum Mode {
    CheckConfig,
    Once,
}

enum Info {
    Help,
    Version,
}

pub fn print_version() {
    println!("{VERSION}");
}

pub fn print_help() {
    println!("{VERSION}");
    println!("{HELP}");
}

pub fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Action, String> {
    let mut args = args.into_iter();
    let mut path = PathBuf::from(DEFAULT_CONFIG);
    let mut mode = None;
    let mut info = None;
    let mut has_config = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--config") if !has_config => {
                path = args
                    .next()
                    .map(PathBuf::from)
                    .ok_or("--config requires PATH")?;
                has_config = true;
            }
            Some("--once") if mode.is_none() => mode = Some(Mode::Once),
            Some("--check-config") if mode.is_none() => mode = Some(Mode::CheckConfig),
            Some("--help") if info.is_none() => info = Some(Info::Help),
            Some("--version") if info.is_none() => info = Some(Info::Version),
            _ => {
                return Err(format!(
                    "unknown, duplicate or conflicting argument: {}",
                    arg.to_string_lossy()
                ))
            }
        }
    }
    if let Some(info) = info {
        if mode.is_some() || has_config {
            return Err("--help/--version cannot be combined with control options".into());
        }
        return Ok(match info {
            Info::Help => Action::Help,
            Info::Version => Action::Version,
        });
    }
    Ok(match mode {
        Some(Mode::CheckConfig) => Action::CheckConfig(path),
        Some(Mode::Once) => Action::Run {
            config: path,
            once: true,
        },
        None => Action::Run {
            config: path,
            once: false,
        },
    })
}
