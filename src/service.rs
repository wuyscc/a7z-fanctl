use crate::{controller::FanController, log};
use signal_hook::{
    consts::{SIGINT, SIGTERM},
    iterator::Signals,
};
use std::{sync::mpsc, time::Instant};

/// Runs the control loop using an injectable stop channel.
pub fn run_with_stop(
    mut controller: FanController,
    once: bool,
    stop: &mpsc::Receiver<i32>,
) -> Result<(), String> {
    let start = Instant::now();
    loop {
        if stop.try_recv().is_ok() {
            return controller.shutdown();
        }
        let step = controller.tick(start.elapsed());
        if once {
            return if stop.try_recv().is_ok() {
                controller.shutdown()
            } else {
                step
            };
        }
        match stop.recv_timeout(controller.wait_duration()) {
            Ok(signal) => {
                log("info", format!("received signal {signal}; shutting down"));
                return controller.shutdown();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("signal channel disconnected".into())
            }
        }
    }
}

/// Blocking runner wired to OS SIGTERM/SIGINT signals.
pub fn run(controller: FanController, once: bool) -> Result<(), String> {
    if once {
        let (_sender, receiver) = mpsc::channel();
        return run_with_stop(controller, true, &receiver);
    }
    let mut signals = Signals::new([SIGTERM, SIGINT]).map_err(|e| format!("signal setup: {e}"))?;
    let handle = signals.handle();
    let (sender, receiver) = mpsc::channel();
    let worker = std::thread::Builder::new()
        .name("signals".into())
        .spawn(move || {
            if let Some(signal) = signals.forever().next() {
                let _ = sender.send(signal);
            }
        })
        .map_err(|e| format!("signal thread: {e}"))?;
    let result = run_with_stop(controller, false, &receiver);
    handle.close();
    worker
        .join()
        .map_err(|_| "signal thread failed".to_owned())?;
    result
}
