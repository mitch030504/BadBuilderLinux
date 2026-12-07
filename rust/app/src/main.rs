mod cli;
mod units;

use std::process::ExitCode;

fn main() -> ExitCode {
    // The parser only routes. The entry point reads raw argv as the original does, so argv the
    // parser rejects (`--version=1`) still gets the original's usage message and exit code.
    let matches = cli::command()
        .try_get_matches()
        .unwrap_or_else(|_| cli::command().get_matches_from([cli::ROOT]));
    let (command, sub) = matches.subcommand().unwrap_or((cli::ROOT, &matches));
    units::dispatch(command, sub).unwrap_or_else(|| {
        eprintln!("{}: no handler for `{command}`", cli::ROOT);
        ExitCode::from(2)
    })
}
