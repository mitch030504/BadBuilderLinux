use portoracle_rs::port::core::runtime;
use std::ffi::OsString;
use std::process::ExitCode;

pub fn run(args: &[OsString]) -> ExitCode {
    let args: Vec<String> = args
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    if args.first().is_some_and(|s| s == "--disk-helper") {
        if cfg!(target_os = "linux")
            && let Err(error) = runtime::protect_helper_from_interrupts()
        {
            eprintln!("Could not protect disk cleanup from interruption: {error}");
            return ExitCode::from(4);
        }
        return ExitCode::from(badbuilder_platform::helper_entry(&args[1..]) as u8);
    }
    if args == ["--version"] {
        println!("{}", env!("BADBUILDER_VERSION"));
        return ExitCode::SUCCESS;
    }
    if !args.is_empty() {
        eprintln!("Usage: BadBuilder [--version]");
        return ExitCode::from(2);
    }
    if !cfg!(any(windows, target_os = "linux")) {
        eprintln!("BadBuilder supports Windows and Linux only; macOS is not supported.");
        return ExitCode::from(3);
    }
    if cfg!(target_os = "linux") && badbuilder_platform::effective_uid() == 0 {
        eprintln!(
            "Run BadBuilder as your desktop user, without sudo. It requests sudo only for USB preparation and cleanup."
        );
        return ExitCode::from(4);
    }
    let log_path = match runtime::initialize() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("BadBuilder could not initialize its diagnostic log: {error}");
            return ExitCode::FAILURE;
        }
    };
    if cfg!(windows) && !badbuilder_platform::is_administrator().unwrap_or(false) {
        eprintln!(
            "On Windows, run BadBuilder from an Administrator terminal so it can safely lock and format the USB drive."
        );
        return ExitCode::from(4);
    }
    match super::application::run() {
        Ok(()) => {
            if runtime::is_cancelled() {
                ExitCode::from(130)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(_) if runtime::is_cancelled() => {
            eprintln!("Operation cancelled before destructive disk preparation began.");
            ExitCode::from(130)
        }
        Err(error) => {
            runtime::log(&format!("Unhandled top-level failure: {error:#}"));
            eprintln!("BadBuilder encountered an unexpected error: {error}");
            eprintln!("Diagnostics were written to {}", log_path.display());
            ExitCode::FAILURE
        }
    }
}
