//! `PeerPressureHomebrewService`: packages the selected homebrew as Peer Pressure installer
//! extras, which the console installer copies to the HDD.
use crate::catalog;
use crate::install::{ensure_file, enumerate_tree};
use crate::models::{Artifact, Exploit, Homebrew, Operation, OperationKind};
use crate::paths::{
    normalize_relative_path, resolve_inside, validate_fat_relative_path, validate_fatx_path,
    validate_identifier, xbox_combine,
};
use anyhow::{Context, Result, bail, ensure};
use std::fs;
use std::path::{Path, PathBuf};

const EXTRAS_ROOT: &str = "BadUpdatePayload/SoftmodExtras";
const EXTRAS_INI: &str = "BadUpdatePayload/SoftmodExtras/SoftmodExtras.ini";

/// `File.ReadAllText`: the encoding its byte-order mark names, otherwise UTF-8, with invalid
/// sequences replaced.
fn read_all_text(path: &Path) -> Result<String> {
    let bytes = fs::read(path)?;
    let utf16 = |bytes: &[u8], little: bool| {
        let units = bytes.chunks(2).map(|pair| match (pair, little) {
            ([a, b], true) => u16::from_le_bytes([*a, *b]),
            ([a, b], false) => u16::from_be_bytes([*a, *b]),
            _ => 0xFFFD,
        });
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect::<String>()
    };
    let utf32 = |bytes: &[u8], little: bool| {
        bytes
            .chunks(4)
            .map(|quad| match <[u8; 4]>::try_from(quad) {
                Ok(quad) => char::from_u32(if little {
                    u32::from_le_bytes(quad)
                } else {
                    u32::from_be_bytes(quad)
                })
                .unwrap_or(char::REPLACEMENT_CHARACTER),
                Err(_) => char::REPLACEMENT_CHARACTER,
            })
            .collect::<String>()
    };
    Ok(match bytes.as_slice() {
        [0xFF, 0xFE, 0, 0, rest @ ..] => utf32(rest, true),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, true),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, false),
        [0, 0, 0xFE, 0xFF, rest @ ..] => utf32(rest, false),
        _ => String::from_utf8_lossy(&bytes).into_owned(),
    })
}

fn combine_destination(destination: &str, relative: &str) -> Result<String> {
    let destination = normalize_relative_path(destination)?;
    let relative = normalize_relative_path(relative)?;
    Ok(if destination == "." {
        relative
    } else if relative == "." {
        destination
    } else {
        format!("{destination}/{relative}")
    })
}

/// Every copied folder and file must also fit the console's FATX limits on the HDD.
fn validate_copied_paths(source: &Path, destination: &str) -> Result<()> {
    ensure!(
        source.is_dir(),
        "Expected staged directory was not found: {}",
        source.display()
    );
    let (directories, files) = enumerate_tree(source)?;
    for path in directories.iter().chain(&files) {
        let relative = path
            .strip_prefix(source)?
            .to_string_lossy()
            .replace('\\', "/");
        validate_fatx_path("Hdd1", &combine_destination(destination, &relative)?)?;
    }
    Ok(())
}

/// Moves each homebrew into the installer's extras folder and appends its section to
/// SoftmodExtras.ini; the default dashboard also names its executable.
pub fn prepare_artifacts(
    homebrew: &[Homebrew],
    launch: Option<&Homebrew>,
    staged: &[(Artifact, PathBuf)],
) -> Result<Vec<(Artifact, PathBuf)>> {
    if let Some(launch) = launch
        && !homebrew
            .iter()
            .any(|entry| entry.artifact.id == launch.artifact.id)
    {
        bail!("The default dashboard must be included in the homebrew selection.");
    }
    let mut prepared = staged.to_vec();
    if homebrew.is_empty() {
        return Ok(prepared);
    }
    let installer_id = catalog::exploits()
        .into_iter()
        .find(|(exploit, _)| *exploit == Exploit::PeerPressure)
        .map(|(_, artifact)| artifact.id)
        .context("The catalog has no Peer Pressure installer.")?;
    let installer_index = prepared
        .iter()
        .position(|(artifact, _)| artifact.id == installer_id)
        .context("The Peer Pressure installer archive was not staged.")?;
    let (installer, installer_root) = prepared[installer_index].clone();
    let mut ini = read_all_text(&resolve_inside(&installer_root, EXTRAS_INI)?)?;
    for entry in homebrew {
        let id = validate_identifier(&entry.artifact.id)?;
        let name = &entry.artifact.name;
        ensure!(
            !name.trim().is_empty() && !name.chars().any(|c| c.is_control() || c == '"'),
            "A Peer Pressure homebrew name cannot contain quotes or control characters."
        );
        let index = prepared
            .iter()
            .position(|(artifact, _)| artifact.id == id)
            .with_context(|| format!("The homebrew archive for {name} was not staged."))?;
        let (artifact, root) = prepared[index].clone();
        let operation = match artifact.operations.as_slice() {
            [operation] if operation.kind == OperationKind::CopyDirectory => operation.clone(),
            _ => bail!(
                "{name} must install from one directory to be packaged as a Peer Pressure extra."
            ),
        };
        let destination = xbox_combine("Hdd1", &[&operation.destination])?;
        validate_fatx_path("Hdd1", &operation.destination)?;
        let source = resolve_inside(&root, operation.source.as_deref().unwrap_or("."))?;
        validate_copied_paths(&source, &operation.destination)?;
        let mut entry_point = None;
        if launch.is_some_and(|launch| launch.artifact.id == id) {
            let relative = entry
                .entry_point
                .as_deref()
                .filter(|path| !path.trim().is_empty())
                .context("The selected default dashboard has no entry point.")?;
            let relative = normalize_relative_path(relative)?;
            validate_fat_relative_path(&relative)?;
            validate_fatx_path(
                "Hdd1",
                &combine_destination(&operation.destination, &relative)?,
            )?;
            ensure_file(&resolve_inside(&source, &relative)?)?;
            entry_point = Some(relative);
        }
        ini.push_str(&format!(
            "\r\n[BadBuilder-{id}]\r\nCategory = \"Homebrew\"\r\nName = \"{name}\"\r\nDescription = \"Installs {name}.\"\r\nSource = \"{id}\"\r\nDestination = \"{destination}\"\r\n"
        ));
        if let Some(entry_point) = entry_point {
            ini.push_str(&format!(
                "DashXex = \"{}\"\r\n",
                entry_point.replace('/', "\\")
            ));
        }
        prepared[index] = (
            Artifact {
                operations: vec![Operation {
                    destination: format!("{EXTRAS_ROOT}/{id}"),
                    ..operation
                }],
                ..artifact
            },
            root,
        );
    }
    let mut operations = installer.operations.clone();
    operations.push(Operation {
        kind: OperationKind::WriteFile,
        destination: EXTRAS_INI.into(),
        source: None,
        contents: Some(ini),
        allowed_overwrite: vec![EXTRAS_INI.into()],
        optional_overwrite: vec![],
    });
    prepared[installer_index] = (
        Artifact {
            operations,
            ..installer
        },
        installer_root,
    );
    Ok(prepared)
}
