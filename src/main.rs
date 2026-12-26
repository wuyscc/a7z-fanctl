#![forbid(unsafe_code)]
use a7z_fanctl::{
    cli::{self, Action},
    config::Config,
    controller::FanController,
    io::{RealIo, DEFAULT_HWMON_ROOT},
    log, service,
};
use std::{env, process::ExitCode, sync::Arc};

fn run() -> Result<(), String> {
    match cli::parse_args(env::args_os().skip(1))? {
        Action::Help => {
            cli::print_help();
            Ok(())
        }
        Action::Version => {
            cli::print_version();
            Ok(())
        }
        Action::CheckConfig(path) => {
            Config::load(&path)?;
            log("info", format!("{}: configuration valid", path.display()));
            Ok(())
        }
        Action::Run { config, once } => {
            let config = Config::load(&config)?;
            let controller = FanController::new(config, Arc::new(RealIo), DEFAULT_HWMON_ROOT)?;
            service::run(controller, once)
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log("error", e);
            ExitCode::FAILURE
        }
    }
}
