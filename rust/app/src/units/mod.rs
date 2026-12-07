//! Written by `rust-anything app lift`: every command is answered in Rust.

use std::process::ExitCode;

use clap::ArgMatches;

mod application;
mod entry;
mod portoracle;

pub fn dispatch(command: &str, matches: &ArgMatches) -> Option<ExitCode> {
    match command {
        "BadBuilder" => Some(portoracle::run(command, matches)),
        _ => None,
    }
}
