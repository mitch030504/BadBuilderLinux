use anyhow::{Result, bail, ensure};
use portoracle_rs::port::core::{
    archive, catalog, cleanup_store, disks, download, install, launch_ini, models::*, paths,
    peer_pressure, runtime,
};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

struct Configuration {
    disk: Option<disks::DiskInfo>,
    exploit: Exploit,
    bootstrap: Bootstrap,
    homebrew: Vec<Homebrew>,
    launch_id: Option<String>,
    firmware: bool,
}

/// Keeps finalization paired with preparation even if output fails or unwinding starts.
struct TargetGuard {
    target: disks::PreparedTarget,
    attempted: bool,
}

impl TargetGuard {
    fn finalize(&mut self) -> Result<disks::FinalizeResult> {
        self.attempted = true;
        if self.target.requires_finalize {
            badbuilder_platform::finalize(&self.target)
        } else {
            Ok(disks::FinalizeResult {
                success: true,
                still_mounted: false,
                error: None,
            })
        }
    }
}

impl Drop for TargetGuard {
    fn drop(&mut self) {
        if !self.attempted && self.target.requires_finalize {
            self.attempted = true;
            if let Err(error) = badbuilder_platform::finalize(&self.target) {
                runtime::log(&format!(
                    "USB finalization during cleanup failed: {error:#}"
                ));
                let _ = writeln!(
                    io::stderr(),
                    "USB cleanup failed. Treat the USB as still mounted at {}: {error}",
                    self.target.mount_root.display()
                );
            }
        }
    }
}

impl Default for Configuration {
    fn default() -> Self {
        Self {
            disk: None,
            exploit: Exploit::BadUpdate,
            bootstrap: Bootstrap::XeUnshackle,
            homebrew: catalog::homebrew(),
            launch_id: None,
            firmware: false,
        }
    }
}

impl Configuration {
    /// `BuilderConfig.IsPeerPressureInstall`.
    fn is_peer_pressure_install(&self) -> bool {
        !self.firmware && self.exploit == Exploit::PeerPressure
    }
    fn launch(&self) -> Option<&Homebrew> {
        self.homebrew
            .iter()
            .find(|h| Some(&h.artifact.id) == self.launch_id.as_ref())
    }
}

fn info(message: &str) {
    println!("{message}");
}
fn warning(message: &str) {
    println!("{message}");
}
fn failure(message: &str) {
    eprintln!("{message}");
}

fn selection(title: &str, labels: &[String]) -> Result<usize> {
    runtime::check_cancelled()?;
    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        return Ok(dialoguer::Select::new()
            .with_prompt(title)
            .items(labels)
            .default(0)
            .interact()?);
    }
    println!("{title}");
    for (index, label) in labels.iter().enumerate() {
        println!("{}. {label}", index + 1);
    }
    loop {
        let line = text("Choice")?;
        if let Ok(index) = line.trim().parse::<usize>()
            && index > 0
            && index <= labels.len()
        {
            return Ok(index - 1);
        }
        eprintln!("Enter a number from 1 to {}.", labels.len());
    }
}

fn choose(title: &str, labels: &[&str]) -> Result<usize> {
    selection(
        title,
        &labels.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
    )
}

fn text(prompt: &str) -> Result<String> {
    runtime::check_cancelled()?;
    print!("{prompt}: ");
    io::stdout().flush()?;
    let mut line = String::new();
    if io::stdin().read_line(&mut line)? == 0 {
        bail!("Input ended.");
    }
    runtime::check_cancelled()?;
    Ok(line.trim_end_matches(['\r', '\n']).to_owned())
}

fn confirm(prompt: &str) -> Result<bool> {
    Ok(matches!(
        text(&format!("{prompt} [y/N]"))?
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "y" | "yes"
    ))
}

fn pause() {
    let _ = text("Press enter to continue...");
}

/// `DiskInfo.ToString`.
fn drive_text(disk: &disks::DiskInfo) -> String {
    format!(
        "{} ({}, {} bytes)",
        disk.identity.model, disk.identity.device_path, disk.identity.size_bytes
    )
}
fn homebrew_names(config: &Configuration) -> String {
    config
        .homebrew
        .iter()
        .map(|h| h.artifact.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The configuration shown above the main menu (`Controls.ShowConfigurationSummary`).
fn summary(config: &Configuration) -> String {
    let drive = config
        .disk
        .as_ref()
        .map_or_else(|| "None selected".into(), drive_text);
    if config.firmware {
        return format!("Target drive: {drive}\n\nUpdate: Update to 2.0.17559.0");
    }
    let launch = config.launch().map(|h| h.artifact.name.as_str());
    if config.is_peer_pressure_install() {
        let extras = homebrew_names(config);
        return format!(
            "Target drive: {drive}\n\nSelected exploit: Peer Pressure\nUSB contents: Official softmod installer + Rock Band Blitz demo (includes XeLL)\nInstaller extras: {}\nDefault dashboard: {}",
            if extras.is_empty() { "None" } else { &extras },
            launch.unwrap_or("None")
        );
    }
    format!(
        "Target drive: {drive}\n\nSelected exploit: {:?}\nSelected bootstrap: {:?}\n\nHomebrew: {}\nDefault launch homebrew: {}",
        config.exploit,
        config.bootstrap,
        homebrew_names(config),
        launch.unwrap_or("N/A")
    )
}

/// `BuilderConfig.ToString`, written into info.txt on the stick. The C# raw strings keep four
/// leading spaces on each line of the normal summary and none on the Peer Pressure one.
fn config_text(config: &Configuration) -> String {
    let drive = config.disk.as_ref().map(drive_text).unwrap_or_default();
    let launch = config.launch().map_or("N/A", |h| h.artifact.name.as_str());
    if config.is_peer_pressure_install() {
        return format!(
            "Target drive: {drive}\n\nSelected exploit: Peer Pressure\nUSB contents: Official softmod installer and Rock Band Blitz demo (includes XeLL).\nInstaller extras: {}\nDefault dashboard: {launch}",
            homebrew_names(config)
        );
    }
    format!(
        "    Target drive: {drive}\n\n    Selected exploit: {:?}\n    Selected bootstrap: {:?}\n\n    Homebrew: {}\n    Default launch homebrew: {launch}",
        config.exploit,
        config.bootstrap,
        homebrew_names(config)
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RootAction {
    ConfigureDrive,
    ConfigureExploit,
    ConfigureBootstrap,
    ConfigureHomebrew,
    UpdateXbox,
    Install,
    RetryCleanup,
    Exit,
}

pub fn run() -> Result<()> {
    let mut config = Configuration::default();
    loop {
        runtime::check_cancelled()?;
        println!(
            "\nBadBuilder v{} — Xbox 360 BadUpdate USB Builder\nCreated by Pdawg\n{}\n",
            env!("CARGO_PKG_VERSION"),
            summary(&config)
        );
        let mut options = vec![
            (RootAction::ConfigureDrive, "Target drive"),
            (RootAction::ConfigureExploit, "Exploit"),
            (RootAction::ConfigureBootstrap, "Post-exploit bootstrap"),
            (RootAction::ConfigureHomebrew, "Homebrew"),
            (RootAction::UpdateXbox, "Update Xbox Dashboard"),
            (RootAction::Install, "Install"),
            (RootAction::Exit, "Exit"),
        ];
        if config.firmware {
            options.retain(|(action, _)| {
                matches!(
                    action,
                    RootAction::ConfigureDrive
                        | RootAction::UpdateXbox
                        | RootAction::Install
                        | RootAction::Exit
                )
            });
        } else if config.is_peer_pressure_install() {
            options.retain(|(action, _)| *action != RootAction::ConfigureBootstrap);
        }
        let pending = cleanup_store::try_load(None);
        if pending.is_some() {
            options.insert(
                options.len() - 1,
                (RootAction::RetryCleanup, "Retry USB cleanup"),
            );
        }
        let labels: Vec<&str> = options.iter().map(|(_, label)| *label).collect();
        let (action, _) = options[choose("Select an action", &labels)?];
        let result = match action {
            RootAction::ConfigureDrive => configure_drive(&mut config),
            RootAction::ConfigureExploit => configure_exploit(&mut config),
            RootAction::ConfigureBootstrap => configure_bootstrap(&mut config),
            RootAction::ConfigureHomebrew => configure_homebrew(&mut config),
            RootAction::UpdateXbox => configure_update(&mut config),
            RootAction::Install => install(&mut config),
            RootAction::RetryCleanup => match &pending {
                Some(pending) => retry_cleanup(pending),
                None => Ok(()),
            },
            RootAction::Exit => return Ok(()),
        };
        if let Err(error) = result {
            runtime::check_cancelled()?;
            runtime::log(&format!("Handled menu action failure: {error:#}"));
            eprintln!("The action could not be completed: {error}");
            pause();
        }
    }
}

fn configure_drive(config: &mut Configuration) -> Result<()> {
    let drives = badbuilder_platform::enumerate()?;
    if drives.is_empty() {
        println!(
            "No eligible writable USB/removable disks were found. System, fixed, and read-only disks are excluded."
        );
        pause();
        return Ok(());
    }
    let mut labels: Vec<String> = drives
        .iter()
        .map(|d| {
            format!(
                "{} — {} ({:.2} GB, {})",
                d.identity.device_path,
                d.identity.model,
                d.identity.size_bytes as f64 / 1024.0_f64.powi(3),
                d.identity.serial.as_deref().unwrap_or("no serial")
            )
        })
        .collect();
    labels.push("Back".into());
    println!("All data will be lost on this drive. Make sure to select the correct drive.");
    let index = selection("Choose target drive", &labels)?;
    if let Some(disk) = drives.get(index) {
        config.disk = Some(disk.clone());
    }
    Ok(())
}

fn configure_exploit(config: &mut Configuration) -> Result<()> {
    let entries = catalog::exploits();
    let mut labels: Vec<_> = entries
        .iter()
        .map(|(_, a)| format!("{} — {}", a.name, a.description))
        .collect();
    labels.push("Back".into());
    if let Some((exploit, _)) = entries.get(selection("Choose exploit", &labels)?) {
        config.exploit = *exploit;
    }
    Ok(())
}

fn configure_bootstrap(config: &mut Configuration) -> Result<()> {
    let entries = catalog::bootstraps();
    let mut labels: Vec<_> = entries
        .iter()
        .map(|(_, a)| format!("{} — {}", a.name, a.description))
        .collect();
    labels.push("Back".into());
    if let Some((bootstrap, _)) = entries.get(selection("Choose post-exploit bootstrap", &labels)?)
    {
        config.bootstrap = *bootstrap;
        if !bootstrap.supports_default_homebrew_launch() && config.launch_id.take().is_some() {
            warning(
                "The default homebrew launch selection was cleared because automatic launching requires XeUnshackle or XeUnshackle Max.",
            );
            pause();
        }
    }
    Ok(())
}

fn configure_update(config: &mut Configuration) -> Result<()> {
    println!(
        "BadUpdate is only compatible with the latest official firmware version, 2.0.17559.0. If your Xbox 360 is not on that version, then you must apply this update before using any exploits."
    );
    match choose("Choose update option", &["Update", "Cancel", "Back"])? {
        0 => config.firmware = true,
        1 => config.firmware = false,
        _ => {}
    }
    Ok(())
}

fn configure_homebrew(config: &mut Configuration) -> Result<()> {
    loop {
        let peer_pressure = config.is_peer_pressure_install();
        if peer_pressure {
            println!(
                "Packages apps for installation to the HDD. Select Install Extras on the console to install them; DashLaunch plugins are unsupported."
            );
        }
        match choose(
            if peer_pressure {
                "Peer Pressure installer extras"
            } else {
                "Homebrew configuration"
            },
            &[
                "Add homebrew",
                "Remove homebrew",
                if peer_pressure {
                    "Set default dashboard"
                } else {
                    "Set default launch"
                },
                if peer_pressure {
                    "Clear default dashboard"
                } else {
                    "Clear default launch"
                },
                "Back",
            ],
        )? {
            0 => add_homebrew(config)?,
            1 if config.homebrew.is_empty() => {
                println!("No custom homebrew entries are configured.");
                pause();
            }
            1 => {
                let mut labels: Vec<_> = config
                    .homebrew
                    .iter()
                    .map(|h| h.artifact.name.clone())
                    .collect();
                labels.push("Back".into());
                let index = selection("Select a homebrew entry to remove", &labels)?;
                if index < config.homebrew.len() {
                    let removed = config.homebrew.remove(index);
                    if config.launch_id.as_ref() == Some(&removed.artifact.id) {
                        config.launch_id = None;
                    }
                    println!("Removed {}.", removed.artifact.name);
                    pause();
                }
            }
            2 => {
                if !peer_pressure && !config.bootstrap.supports_default_homebrew_launch() {
                    warning("Automatic homebrew launch requires XeUnshackle or XeUnshackle Max.");
                    pause();
                    continue;
                }
                let available: Vec<_> = config
                    .homebrew
                    .iter()
                    .filter(|h| h.entry_point.is_some())
                    .collect();
                if available.is_empty() {
                    println!(
                        "No homebrew entries with a known entry point are currently available to launch."
                    );
                    pause();
                    continue;
                }
                let mut labels: Vec<_> =
                    available.iter().map(|h| h.artifact.name.clone()).collect();
                labels.push("Back".into());
                let title = if peer_pressure {
                    "Choose default dashboard"
                } else {
                    "Choose default launch program"
                };
                if let Some(homebrew) = available.get(selection(title, &labels)?) {
                    config.launch_id = Some(homebrew.artifact.id.clone());
                }
            }
            3 => config.launch_id = None,
            _ => return Ok(()),
        }
    }
}

/// `Path.GetFileNameWithoutExtension`: `.hidden` has no name, `a.tar.gz` is `a.tar`.
fn file_name_without_extension(path: &str) -> &str {
    let separators: &[char] = if cfg!(windows) {
        &['\\', '/', ':']
    } else {
        &['/']
    };
    let name = path.rsplit(separators).next().unwrap_or_default();
    name.rfind('.').map_or(name, |dot| &name[..dot])
}

/// The reference reports each problem and returns to the homebrew menu.
fn add_homebrew(config: &mut Configuration) -> Result<()> {
    let typed = paths::normalize_user_path(&text("Enter the homebrew archive path")?);
    if !Path::new(&typed).is_file() {
        println!("Select an existing archive file.");
        pause();
        return Ok(());
    }
    let entry_point = if choose(
        "Would you like to scan for an entry point in this archive?",
        &["Yes", "No"],
    )? == 0
    {
        let scanned = archive::find_entry_points(Path::new(&typed), true).and_then(|root| {
            if root.len() == 1 {
                Ok(root)
            } else {
                archive::find_entry_points(Path::new(&typed), false)
            }
        });
        // The reference catches its own checks and I/O here; SharpCompress's exceptions reach
        // the main menu's handler instead.
        let entries = match scanned {
            Ok(entries) => entries,
            Err(error) if archive::failure_kind(&error).is_library() => return Err(error),
            Err(error) => {
                println!("That file could not be opened as an archive: {error}");
                pause();
                return Ok(());
            }
        };
        if entries.is_empty() {
            println!("The archive does not contain an .xex entry point.");
            pause();
            return Ok(());
        }
        let index = if entries.len() == 1 {
            0
        } else {
            selection("Choose the homebrew entry point", &entries)?
        };
        Some(entries[index].clone())
    } else {
        None
    };
    let stem = file_name_without_extension(&paths::normalize_user_path(&typed)).to_owned();
    let name = match paths::sanitize_fat_name(&stem) {
        Ok(name) => name,
        Err(error) => {
            println!("{error}");
            pause();
            return Ok(());
        }
    };
    if config
        .homebrew
        .iter()
        .any(|h| paths::ordinal_ignore_case_eq(&h.artifact.name, &name))
    {
        println!("A homebrew destination named '{name}' is already configured.");
        pause();
        return Ok(());
    }
    let source = paths::full_path(Path::new(&typed))?;
    let artifact = Artifact {
        id: format!("homebrew-{}", uuid::Uuid::new_v4().simple()),
        name: name.clone(),
        description: "Custom homebrew".into(),
        destination: "homebrew".into(),
        source: None,
        operations: vec![Operation {
            kind: OperationKind::CopyDirectory,
            destination: format!("Apps/{name}"),
            source: Some(".".into()),
            contents: None,
            allowed_overwrite: vec![],
            optional_overwrite: vec![],
        }],
        priority: Priority::Homebrew,
        local_archive: Some(source),
        layout: Some(Layout {
            required_paths: vec![".".into()],
            single_top_level: false,
        }),
    };
    config.homebrew.push(Homebrew {
        artifact,
        entry_point,
    });
    println!("Added {name}.");
    pause();
    Ok(())
}

/// `BuilderApp.ValidateConfiguration`.
fn validate_configuration(config: &Configuration) -> Result<()> {
    if config.disk.is_none() {
        bail!("Select a target drive.");
    }
    if config.firmware || config.is_peer_pressure_install() {
        return Ok(());
    }
    let Some(launch) = config.launch() else {
        return Ok(());
    };
    if !config.bootstrap.supports_default_homebrew_launch() {
        bail!("Automatic homebrew launch requires XeUnshackle or XeUnshackle Max.");
    }
    if launch
        .entry_point
        .as_deref()
        .is_none_or(|e| e.trim().is_empty())
    {
        bail!("The selected default homebrew has no valid entry point.");
    }
    Ok(())
}

/// `BuilderApp.RetryCleanupAsync`: finalizes a USB a previous run left prepared.
fn retry_cleanup(pending: &disks::PreparedTarget) -> Result<()> {
    info(&format!(
        "Device: {} ({})",
        pending.identity.device_path, pending.identity.model
    ));
    info(&format!("Mount: {}", pending.mount_root.display()));
    let result = badbuilder_platform::finalize(pending)?;
    if result.success {
        if let Err(error) = cleanup_store::clear(None) {
            runtime::log(&format!(
                "Could not clear the pending USB cleanup record: {error:#}"
            ));
            warning(
                "The USB was cleaned up, but the pending cleanup record could not be removed. Retry cleanup to clear it.",
            );
        }
        info(if cfg!(target_os = "linux") {
            "USB cleanup completed and the drive was safely unmounted."
        } else {
            "USB cleanup completed."
        });
    } else {
        let message = result.error.unwrap_or_else(|| "USB cleanup failed.".into());
        warning(&if result.still_mounted {
            format!(
                "{message} The USB remains mounted at {}.",
                pending.mount_root.display()
            )
        } else {
            message.clone()
        });
        runtime::log(&format!("USB finalization retry failed: {message}"));
    }
    pause();
    Ok(())
}

/// `InstallExecutionResult`.
struct Execution {
    revalidated: disks::DiskInfo,
    copied: bool,
    finalized: bool,
    format_completed: bool,
    cancelled_before_prepare: bool,
    error: Option<anyhow::Error>,
}

/// Whether the revalidated disk still has a volume mounted at the prepared root.
fn is_expected_mount(disk: &disks::DiskInfo, mount_root: &Path) -> bool {
    let separators: &[char] = &['/', '\\'];
    let mount = mount_root.to_string_lossy();
    let expected = mount.trim_end_matches(separators);
    disk.volumes
        .iter()
        .flat_map(|volume| &volume.mount_points)
        .map(|path| path.trim_end_matches(separators))
        .any(|path| {
            if cfg!(windows) {
                paths::ordinal_ignore_case_eq(path, expected)
            } else {
                path == expected
            }
        })
}

/// `InstallCoordinator.FinalizeAsync`: whether the USB was cleaned up; failures are reported.
fn finalize_target(guard: &mut TargetGuard) -> bool {
    let mount = guard.target.mount_root.display().to_string();
    match guard.finalize() {
        Ok(result) if result.success => {
            if let Err(error) = cleanup_store::clear(None) {
                runtime::log(&format!(
                    "Could not clear the pending USB cleanup record: {error:#}"
                ));
                warning(
                    "The USB was cleaned up, but the pending cleanup record could not be removed. Retry cleanup to clear it.",
                );
            }
            true
        }
        Ok(result) => {
            let message = result.error.unwrap_or_else(|| "USB cleanup failed.".into());
            warning(&if result.still_mounted {
                format!("{message} The USB remains mounted at {mount}.")
            } else {
                message.clone()
            });
            runtime::log(&format!("USB finalization failed: {message}"));
            false
        }
        Err(error) => {
            runtime::log(&format!("Unexpected USB finalization failure: {error:#}"));
            warning(&format!(
                "USB cleanup failed unexpectedly. Treat the USB as still mounted at {mount} and close programs using it before retrying."
            ));
            false
        }
    }
}

/// `InstallCoordinator.ExecuteAsync`: the irreversible part of an installation. The disk is
/// revalidated, the exact device path confirmed, then the USB is formatted, a cleanup record
/// saved, the plan copied onto the still-associated mount, and the USB finalized.
fn coordinate(selected: disks::DiskInfo, plan: &install::InstallPlan) -> Result<Execution> {
    let mut current = selected;
    let unchanged = |current: disks::DiskInfo, cancelled| Execution {
        revalidated: current,
        copied: false,
        finalized: true,
        format_completed: false,
        cancelled_before_prepare: cancelled,
        error: None,
    };
    let confirmed = (|| -> Result<bool> {
        current = badbuilder_platform::revalidate(&current.identity)?;
        println!();
        warning("The next step permanently erases the selected disk.");
        info(&format!("Device: {}", current.identity.device_path));
        info(&format!("Model: {}", current.identity.model));
        info(&format!(
            "Size: {:.2} GiB",
            current.identity.size_bytes as f64 / 1024.0_f64.powi(3)
        ));
        info(&format!(
            "Serial/WWN: {}",
            current
                .identity
                .serial
                .as_deref()
                .or(current.identity.wwn.as_deref())
                .unwrap_or("not reported")
        ));
        let confirmation = text(&format!(
            "Type the exact device path '{}' to continue",
            current.identity.device_path
        ))?;
        let matches = if cfg!(windows) {
            paths::ordinal_ignore_case_eq(&confirmation, &current.identity.device_path)
        } else {
            confirmation == current.identity.device_path
        };
        if !matches {
            warning("Device-path confirmation did not match. Nothing was formatted.");
            pause();
            return Ok(false);
        }
        runtime::check_cancelled()?;
        Ok(true)
    })();
    match confirmed {
        Ok(true) => {}
        Ok(false) => return Ok(unchanged(current, false)),
        Err(_) if runtime::is_cancelled() => return Ok(unchanged(current, true)),
        Err(error) => return Err(error),
    }
    warning(
        "Disk preparation has started. Ctrl+C cancellation is disabled until cleanup finishes.",
    );
    let blocked = runtime::CancellationBlock::new();
    let mut prepared = TargetGuard {
        target: badbuilder_platform::prepare(&current.identity)?,
        attempted: false,
    };
    if prepared.target.requires_finalize
        && let Err(error) = cleanup_store::save(&prepared.target, None)
    {
        runtime::log(&format!(
            "Could not save the pending USB cleanup record: {error:#}"
        ));
        warning(
            "The pending USB cleanup record could not be saved. If cleanup fails, the USB may remain mounted.",
        );
    }
    info("Copying the fully validated installation plan.");
    let mount_root = prepared.target.mount_root.clone();
    let copied = (|| -> Result<()> {
        // The device can be swapped or the volume unmounted while the plan is copied: the disk is
        // revalidated right before writing, and the prepared mount must still belong to it.
        current = badbuilder_platform::revalidate(&current.identity)?;
        ensure!(
            is_expected_mount(&current, &mount_root),
            "The prepared volume {} is no longer associated with {}.",
            mount_root.display(),
            current.identity.device_path
        );
        install::execute(plan, &mount_root)
    })();
    let finalized = if prepared.target.requires_finalize {
        finalize_target(&mut prepared)
    } else {
        prepared.attempted = true;
        true
    };
    drop(prepared);
    drop(blocked);
    Ok(Execution {
        revalidated: current,
        copied: copied.is_ok(),
        finalized,
        format_completed: true,
        cancelled_before_prepare: false,
        error: copied.err(),
    })
}

/// Downloads, stages and plans everything, then hands the irreversible part to `coordinate`.
fn install(config: &mut Configuration) -> Result<()> {
    if cleanup_store::try_load(None).is_some() {
        bail!(
            "A previous USB cleanup is still pending. Run Retry USB cleanup from the main menu before starting a new installation."
        );
    }
    let mut run_root = None;
    let mut copied = false;
    let mut finalized = true;
    let mut failure_needs_pause = false;
    let result = (|| -> Result<Option<()>> {
        validate_configuration(config)?;
        if config.is_peer_pressure_install() {
            warning(
                "Peer Pressure requires a supported Xbox 360 and an HDD (mechanical recommended). Corona and Winchester are unsupported.",
            );
            warning(
                "The console installer modifies NAND and HDD security sectors. Create and keep a system backup before installing; failure may require a hardware NAND flasher.",
            );
            info(
                "This prepares the official installer USB. Follow https://github.com/grimdoomer/Xbox360PeerPressure/wiki/Installation",
            );
        }
        let selected = config
            .disk
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Select a target drive."))?;
        let artifacts = catalog::selected_artifacts(
            config.exploit,
            config.bootstrap,
            &config.homebrew,
            config.firmware,
        );
        ensure!(
            !artifacts.is_empty(),
            "No artifacts are configured for installation."
        );
        let root = paths::create_run_root()?;
        let staging = root.path().join("staging");
        run_root = Some(root);
        std::fs::create_dir_all(&staging)?;
        let download_root = paths::cache_root()?.join("downloads");
        std::fs::create_dir_all(&download_root)?;
        let downloaded = download::download(
            &artifacts,
            &download_root,
            &mut |artifact, reason| {
                println!(
                    "{} is unavailable online: {reason}. Provide a local archive. Nothing will be skipped.",
                    artifact.name
                );
                Ok(PathBuf::from(paths::normalize_user_path(&text(
                    "Archive path",
                )?)))
            },
            &mut |artifact| {
                println!(
                    "{}",
                    if artifact.bytes_changed {
                        format!(
                            "The bytes for {} changed since the last approval.",
                            artifact.display_name
                        )
                    } else {
                        format!(
                            "No trusted checksum is published for {}.",
                            artifact.display_name
                        )
                    }
                );
                println!(
                    "Source: {}\nRelease: {}\nAsset: {}\nComputed SHA-256: {}",
                    artifact.source, artifact.release, artifact.asset, artifact.sha256
                );
                confirm("Use these exact unverified bytes?")
            },
        )?;
        info(&if downloaded.downloaded_count > 0 {
            format!(
                "{} download(s) completed and verified.",
                downloaded.downloaded_count
            )
        } else {
            "All required artifacts passed cache and checksum validation.".into()
        });
        info("Inspecting and extracting required archives.");
        let mut staged = Vec::new();
        for (artifact, path) in downloaded.artifacts {
            let limits =
                archive::ExtractionLimits::create_default(&staging, selected.identity.size_bytes)?;
            let extracted = archive::extract(&artifact.id, &path, &staging, limits)?;
            archive::validate_layout(&artifact, &extracted)?;
            staged.push((artifact, extracted));
        }
        if config.is_peer_pressure_install() {
            staged = peer_pressure::prepare_artifacts(&config.homebrew, config.launch(), &staged)?;
        }
        if !config.firmware
            && !config.is_peer_pressure_install()
            && let Some(launch) = config.launch()
        {
            let relative = launch_ini::validate_staged_entry_point(&staged, launch)?;
            let xbox = paths::xbox_combine("Usb", &relative.split('/').collect::<Vec<_>>())?;
            let bootstrap_id = catalog::bootstraps()
                .into_iter()
                .find(|(bootstrap, _)| *bootstrap == config.bootstrap)
                .map(|(_, artifact)| artifact.id)
                .ok_or_else(|| anyhow::anyhow!("The selected bootstrap is not in the catalog."))?;
            if !launch_ini::configure_staged_launch(&staged, &bootstrap_id, launch, &xbox)? {
                warning("launch.ini was not present. Automatic startup will not be configured.");
            }
        }
        let extra = vec![
            Operation {
                kind: OperationKind::WriteFile,
                destination: "name.txt".into(),
                source: None,
                contents: Some("USB Storage Device".into()),
                allowed_overwrite: vec![],
                optional_overwrite: vec![],
            },
            Operation {
                kind: OperationKind::WriteFile,
                destination: "info.txt".into(),
                source: None,
                contents: Some(format!(
                    "This drive was created with BadBuilder by Pdawg.\nhttps://github.com/Pdawg-bytes/BadBuilder\n\nConfiguration:{}{}",
                    if cfg!(windows) { "\r\n" } else { "\n" },
                    config_text(config)
                )),
                allowed_overwrite: vec![],
                optional_overwrite: vec![],
            },
        ];
        let plan = install::build_plan(&staged, &extra, selected.identity.size_bytes)?;
        let execution = coordinate(selected, &plan)?;
        config.disk = Some(execution.revalidated);
        if execution.cancelled_before_prepare {
            return Ok(None);
        }
        if let Some(error) = execution.error {
            runtime::log(&format!("Handled installation failure: {error:#}"));
            failure(&if execution.format_completed {
                format!("The USB was formatted, but copying failed: {error}")
            } else {
                format!("Installation failed: {error}")
            });
            failure_needs_pause = true;
        }
        copied = execution.copied;
        finalized = execution.finalized;
        Ok(Some(()))
    })();
    let cancelled = match result {
        Ok(outcome) => outcome.is_none(),
        Err(_) if runtime::is_cancelled() => true,
        Err(error) => {
            runtime::log(&format!("Handled installation failure: {error:#}"));
            failure(&format!("Installation failed: {error}"));
            failure_needs_pause = true;
            false
        }
    };
    if let Some(root) = run_root
        && let Err(error) = root.close()
    {
        runtime::log(&format!(
            "Could not remove transient staging data: {error:#}"
        ));
    }
    if cancelled {
        warning(
            "Installation was cancelled before disk preparation. The selected disk was not formatted.",
        );
        pause();
        return Ok(());
    }
    if copied {
        info(if !finalized {
            "All files were copied, but review the cleanup warning before removing the USB."
        } else if cfg!(target_os = "linux") {
            "Your USB drive is ready for use and was safely unmounted."
        } else {
            "Your USB drive is ready for use. Eject it normally from Windows."
        });
        if config.is_peer_pressure_install() {
            info(
                "On the Xbox 360, launch the Rock Band Blitz demo and press A at the title screen. Create and keep a system backup. Select Install Extras and choose the packaged homebrew, including your selected default dashboard.",
            );
        }
        pause();
    } else if failure_needs_pause {
        pause();
    }
    Ok(())
}
