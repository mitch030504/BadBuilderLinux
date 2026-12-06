use std::io::Write;
use std::process::{Command, Stdio};

fn run(input: &str) -> Result<std::process::Output, Box<dyn std::error::Error>> {
    let cache = tempfile::tempdir()?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_badbuilder"))
        .env("XDG_CACHE_HOME", cache.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input.as_bytes())?;
    }
    Ok(child.wait_with_output()?)
}

#[test]
fn version_and_argument_errors_keep_the_cli_contract() -> Result<(), Box<dyn std::error::Error>> {
    let version = Command::new(env!("CARGO_BIN_EXE_badbuilder"))
        .arg("--version")
        .output()?;
    assert!(version.status.success());
    assert!(String::from_utf8_lossy(&version.stdout).starts_with("2.2.0"));
    let invalid = Command::new(env!("CARGO_BIN_EXE_badbuilder"))
        .arg("--version")
        .arg("extra")
        .output()?;
    assert_eq!(invalid.status.code(), Some(2));
    assert_eq!(invalid.stderr, b"Usage: BadBuilder [--version]\n");
    Ok(())
}

#[test]
fn native_menus_preserve_configuration_choices_and_exit() -> Result<(), Box<dyn std::error::Error>>
{
    // Choose the pinned beta, then FreeMyXe, enter/leave homebrew, then exit.
    let result = run("2\n2\n3\n2\n4\n5\n7\n")?;
    if result.status.code() == Some(4) {
        return Ok(());
    } // Interactive root is intentionally refused.
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let text = String::from_utf8(result.stdout)?;
    assert!(text.contains("ABadAvatar 1.3 Beta"));
    assert!(text.contains("Selected exploit: ABadAvatar13Beta"));
    assert!(text.contains("Selected bootstrap: FreeMyXe"));
    assert!(text.contains("Homebrew configuration"));
    Ok(())
}

#[test]
fn dashboard_mode_limits_the_menu_and_cancel_restores_it() -> Result<(), Box<dyn std::error::Error>>
{
    let result = run("5\n1\n2\n2\n7\n")?;
    if result.status.code() == Some(4) {
        return Ok(());
    }
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let text = String::from_utf8(result.stdout)?;
    assert!(text.contains("2.0.17559.0"));
    assert!(text.contains("4. Exit"));
    assert!(text.contains("7. Exit"));
    Ok(())
}

#[test]
fn installation_without_a_selected_disk_never_reaches_preparation()
-> Result<(), Box<dyn std::error::Error>> {
    let result = run("6\n\n7\n")?;
    if result.status.code() == Some(4) {
        return Ok(());
    }
    assert!(result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Select a target drive."));
    assert!(!String::from_utf8_lossy(&result.stdout).contains("Disk preparation has started"));
    Ok(())
}

#[test]
fn homebrew_problems_return_to_the_homebrew_menu() -> Result<(), Box<dyn std::error::Error>> {
    // Homebrew, remove all three bundled apps, remove with none left, add a missing file, back, exit.
    let result = run("4\n2\n1\n\n2\n1\n\n2\n1\n\n2\n\n1\n/nonexistent/archive.zip\n\n5\n7\n")?;
    if result.status.code() == Some(4) {
        return Ok(());
    }
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let text = String::from_utf8(result.stdout)?;
    assert!(text.contains("No custom homebrew entries are configured."));
    assert!(text.contains("Select an existing archive file."));
    assert_eq!(text.matches("Homebrew configuration").count(), 6);
    assert!(!String::from_utf8_lossy(&result.stderr).contains("could not be completed"));
    Ok(())
}
