use anyhow::{Result, bail};
use portoracle_rs::port::core::{
    archive, catalog, disks, download, install, launch_ini, models::*, paths, runtime,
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

fn summary(config: &Configuration) -> String {
    let drive = config
        .disk
        .as_ref()
        .map(|d| {
            format!(
                "{} ({}, {} bytes)",
                d.identity.model, d.identity.device_path, d.identity.size_bytes
            )
        })
        .unwrap_or_else(|| "None selected".into());
    let homebrew = config
        .homebrew
        .iter()
        .map(|h| h.artifact.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let launch = config
        .homebrew
        .iter()
        .find(|h| Some(&h.artifact.id) == config.launch_id.as_ref())
        .map(|h| h.artifact.name.as_str())
        .unwrap_or("N/A");
    format!(
        "Target drive: {drive}\n\nSelected exploit: {:?}\nSelected bootstrap: {:?}\n\nHomebrew: {homebrew}\nDefault launch homebrew: {launch}",
        config.exploit, config.bootstrap
    )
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
        let action = if config.firmware {
            match choose(
                "Select an action",
                &["Target drive", "Update Xbox Dashboard", "Install", "Exit"],
            )? {
                0 => 0,
                1 => 4,
                2 => 5,
                _ => 6,
            }
        } else {
            choose(
                "Select an action",
                &[
                    "Target drive",
                    "Exploit",
                    "Post-exploit bootstrap",
                    "Homebrew",
                    "Update Xbox Dashboard",
                    "Install",
                    "Exit",
                ],
            )?
        };
        let result = match action {
            0 => configure_drive(&mut config),
            1 => configure_exploit(&mut config),
            2 => configure_bootstrap(&mut config),
            3 => configure_homebrew(&mut config),
            4 => configure_update(&mut config),
            5 => install(&mut config),
            _ => return Ok(()),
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
        if *bootstrap != Bootstrap::XeUnshackle && config.launch_id.take().is_some() {
            println!(
                "The default homebrew launch selection was cleared because automatic launching requires XeUnshackle."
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
        match choose(
            "Homebrew configuration",
            &[
                "Add homebrew",
                "Remove homebrew",
                "Set default launch",
                "Clear default launch",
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
                if config.bootstrap != Bootstrap::XeUnshackle {
                    println!("Automatic homebrew launch requires the XeUnshackle bootstrap.");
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
                if let Some(homebrew) =
                    available.get(selection("Choose default launch program", &labels)?)
                {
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

fn install(config: &mut Configuration) -> Result<()> {
    let selected = config
        .disk
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Select a target drive."))?
        .clone();
    let launch = config
        .homebrew
        .iter()
        .find(|h| Some(&h.artifact.id) == config.launch_id.as_ref());
    if !config.firmware
        && let Some(homebrew) = launch
    {
        if config.bootstrap != Bootstrap::XeUnshackle {
            bail!("Automatic homebrew launch requires the XeUnshackle bootstrap.");
        }
        if homebrew.entry_point.as_deref().is_none_or(str::is_empty) {
            bail!("The selected default homebrew has no valid entry point.");
        }
    }
    let artifacts = catalog::selected_artifacts(
        config.exploit,
        config.bootstrap,
        &config.homebrew,
        config.firmware,
    );
    let run_root = tempfile::Builder::new()
        .prefix("BadBuilder-run-")
        .tempdir()?;
    let staging = run_root.path().join("staging");
    std::fs::create_dir_all(&staging)?;
    let download_root = paths::cache_root()?.join("downloads");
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
    println!(
        "{} download(s) completed and verified.",
        downloaded.downloaded_count
    );
    let mut staged = Vec::new();
    for (artifact, path) in downloaded.artifacts {
        let limits =
            archive::ExtractionLimits::create_default(&staging, selected.identity.size_bytes)?;
        let extracted = archive::extract(&artifact.id, &path, &staging, limits)?;
        archive::validate_layout(&artifact, &extracted)?;
        staged.push((artifact, extracted));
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
                summary(config)
            )),
            allowed_overwrite: vec![],
            optional_overwrite: vec![],
        },
    ];
    let plan = install::build_plan(&staged, &extra, selected.identity.size_bytes)?;
    let selected = badbuilder_platform::revalidate(&selected.identity)?;
    config.disk = Some(selected.clone());
    println!(
        "The next step permanently erases the selected disk.\nDevice: {}\nModel: {}\nSize: {:.2} GiB\nSerial/WWN: {}",
        selected.identity.device_path,
        selected.identity.model,
        selected.identity.size_bytes as f64 / 1024.0_f64.powi(3),
        selected
            .identity
            .serial
            .as_deref()
            .or(selected.identity.wwn.as_deref())
            .unwrap_or("not reported")
    );
    let confirmation = text(&format!(
        "Type the exact device path '{}' to continue",
        selected.identity.device_path
    ))?;
    let matches = if cfg!(windows) {
        confirmation.eq_ignore_ascii_case(&selected.identity.device_path)
    } else {
        confirmation == selected.identity.device_path
    };
    if !matches {
        println!("Device-path confirmation did not match. Nothing was formatted.");
        pause();
        return Ok(());
    }
    runtime::check_cancelled()?;
    println!(
        "Disk preparation has started. Ctrl+C cancellation is disabled until cleanup finishes."
    );
    let blocked = runtime::CancellationBlock::new();
    let mut prepared = TargetGuard {
        target: badbuilder_platform::prepare(&selected.identity)?,
        attempted: false,
    };
    let target = &prepared.target;
    let copied = (|| -> Result<()> {
        writeln!(
            io::stdout(),
            "Copying the fully validated installation plan."
        )?;
        install::execute(&plan, &target.mount_root)?;
        if let Some(homebrew) = launch {
            let name = paths::sanitize_fat_name(&homebrew.artifact.name)?;
            let entry = homebrew.entry_point.as_deref().ok_or_else(|| {
                anyhow::anyhow!("The selected default homebrew has no valid entry point.")
            })?;
            let xbox = paths::xbox_combine("Usb", &["Apps", &name, entry])?;
            if !launch_ini::update_default(&target.mount_root.join("launch.ini"), &xbox)? {
                writeln!(
                    io::stdout(),
                    "launch.ini was not present. Dashlaunch automatic startup was not configured."
                )?;
            }
        }
        Ok(())
    })();
    let mount_root = target.mount_root.clone();
    let finalized = prepared.finalize();
    let clean = match finalized {
        Ok(result) if result.success => true,
        Ok(result) => {
            eprintln!(
                "USB cleanup failed: {}{}",
                result.error.unwrap_or_else(|| "USB cleanup failed.".into()),
                if result.still_mounted {
                    format!(" The USB remains mounted at {}.", mount_root.display())
                } else {
                    String::new()
                }
            );
            false
        }
        Err(error) => {
            eprintln!(
                "USB cleanup failed unexpectedly. Treat the USB as still mounted at {}: {error}",
                mount_root.display()
            );
            runtime::log(&format!("USB finalization failure: {error:#}"));
            false
        }
    };
    drop(prepared);
    if let Err(error) = run_root.close() {
        runtime::log(&format!(
            "Could not remove transient staging data: {error:#}"
        ));
    }
    drop(blocked);
    copied?;
    println!(
        "{}",
        if !clean {
            "All files were copied, but review the cleanup warning before removing the USB."
        } else if cfg!(target_os = "linux") {
            "Your USB drive is ready for use and was safely unmounted."
        } else {
            "Your USB drive is ready for use. Eject it normally from Windows."
        }
    );
    pause();
    Ok(())
}
