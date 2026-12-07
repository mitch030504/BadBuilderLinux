use std::io::Write;
use std::process::{Command, Stdio};

fn run(input: &str) -> Result<std::process::Output, Box<dyn std::error::Error>> {
    run_with_cache(input, &tempfile::tempdir()?)
}

fn run_with_cache(
    input: &str,
    cache: &tempfile::TempDir,
) -> Result<std::process::Output, Box<dyn std::error::Error>> {
    // The cache lives under XDG_CACHE_HOME on Linux and LOCALAPPDATA on Windows.
    let mut child = Command::new(env!("CARGO_BIN_EXE_badbuilder"))
        .env("XDG_CACHE_HOME", cache.path())
        .env("LOCALAPPDATA", cache.path())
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
    assert!(String::from_utf8_lossy(&version.stdout).starts_with(env!("CARGO_PKG_VERSION")));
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
    // Choose the pinned beta (after Peer Pressure and ABadAvatar), then FreeMyXe (after both
    // XeUnshackles), enter and leave homebrew, then exit.
    let result = run("2\n3\n3\n3\n4\n5\n7\n")?;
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

#[test]
fn peer_pressure_hides_the_bootstrap_and_renames_homebrew() -> Result<(), Box<dyn std::error::Error>>
{
    // Exploit: Peer Pressure; the menu loses its bootstrap entry, so Homebrew is 3 and Exit 6.
    let result = run("2\n1\n3\n3\n3\n5\n6\n")?;
    if result.status.code() == Some(4) {
        return Ok(());
    }
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let text = String::from_utf8(result.stdout)?;
    assert!(text.contains("Selected exploit: Peer Pressure"));
    assert!(text.contains("Installer extras: Aurora"));
    assert!(text.contains("Peer Pressure installer extras"));
    assert!(text.contains("Set default dashboard"));
    assert!(text.contains("DashLaunch plugins are unsupported"));
    assert!(text.contains("6. Exit"));
    Ok(())
}

#[test]
fn a_pending_cleanup_adds_retry_and_blocks_installation() -> Result<(), Box<dyn std::error::Error>>
{
    let cache = tempfile::tempdir()?;
    let folder = if cfg!(windows) {
        cache.path().join("BadBuilder").join("Cache")
    } else {
        cache.path().join("badbuilder")
    };
    std::fs::create_dir_all(&folder)?;
    std::fs::write(
        folder.join("pending-cleanup.json"),
        format!(
            r#"{{"devicePath":"/dev/sdz","fingerprint":"{}","model":"Stick","cleanupToken":"{}","mountRoot":"/run/badbuilder/1000/x","backend":"linux"}}"#,
            "A".repeat(64),
            "b".repeat(32)
        ),
    )?;
    // Install is refused while the record exists; Retry USB cleanup sits before Exit.
    let result = run_with_cache("6\n\n8\n", &cache)?;
    if result.status.code() == Some(4) {
        return Ok(());
    }
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("7. Retry USB cleanup"));
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("A previous USB cleanup is still pending.")
    );
    Ok(())
}
