#![forbid(unsafe_code)]
pub mod cli;
pub mod config;
pub mod controller;
pub mod io;
pub mod service;

pub fn log(level: &str, message: impl std::fmt::Display) {
    eprintln!("{level}: {message}");
}
