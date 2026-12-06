//! Glue from the front door to `portoracle-rs`: the Rust entry point answers every invocation.

use std::process::ExitCode;

use clap::ArgMatches;

pub fn run(_command: &str, _matches: &ArgMatches) -> ExitCode {
    // The parser only routes; entry::run re-reads raw argv so it sees exactly what the original did.
    let argv: Vec<_> = std::env::args_os().skip(1).collect();
    super::entry::run(&argv)
}
