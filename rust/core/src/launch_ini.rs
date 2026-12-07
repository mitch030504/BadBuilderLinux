use crate::install::{ensure_file, resolve_staged_source};
use crate::models::{Artifact, Homebrew, OperationKind};
use crate::paths::{
    full_path, normalize_relative_path, ordinal_fold, ordinal_ignore_case_eq, resolve_inside,
    validate_fat_relative_path,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    Latin1,
}

/// The text could not be decoded (`DecoderFallbackException` in the reference).
#[derive(Debug)]
pub struct DecodeError(String);

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DecodeError {}

/// `ValidateDefaultPath`: the launch path must be safe to write into an INI value.
fn validate_default_path(path: &str) -> Result<()> {
    if path.chars().all(char::is_whitespace)
        || path
            .chars()
            .any(|character| character < '\u{20}' || matches!(character, '"' | ';' | '#' | '='))
    {
        bail!(
            "The launch path contains characters that cannot be written safely to launch.ini: {path}"
        );
    }
    Ok(())
}

fn staged_index(staged: &[(Artifact, PathBuf)], id: &str) -> Option<usize> {
    staged.iter().position(|(artifact, _)| artifact.id == id)
}

/// `ValidateStagedEntryPoint`: the default homebrew's entry point as the plan will install it,
/// checked against the staged files rather than derived from the display name.
pub fn validate_staged_entry_point(
    staged: &[(Artifact, PathBuf)],
    launch: &Homebrew,
) -> Result<String> {
    let id = &launch.artifact.id;
    let index = staged_index(staged, id)
        .with_context(|| format!("The selected homebrew artifact was not staged: {id}"))?;
    let (artifact, staging) = &staged[index];
    let mut copy = None;
    for operation in &artifact.operations {
        if operation.kind != OperationKind::CopyDirectory {
            continue;
        }
        ensure!(
            copy.is_none(),
            "{} has more than one directory installation operation.",
            artifact.name
        );
        copy = Some(operation);
    }
    let copy =
        copy.with_context(|| format!("{} does not install a homebrew directory.", artifact.name))?;
    let source = resolve_staged_source(staging, copy)?;
    ensure!(
        source.is_dir(),
        "Expected staged directory was not found: {}",
        source.display()
    );
    let entry_point = launch
        .entry_point
        .as_deref()
        .filter(|path| !path.trim().is_empty())
        .context("The selected default homebrew has no valid entry point.")?;
    let entry_point = normalize_relative_path(entry_point)?;
    validate_fat_relative_path(&entry_point)?;
    ensure_file(&resolve_inside(&source, &entry_point)?)?;
    let destination = normalize_relative_path(&copy.destination)?;
    let installed = if destination == "." {
        entry_point
    } else {
        format!("{destination}/{entry_point}")
    };
    validate_fat_relative_path(&installed)?;
    Ok(installed)
}

/// `FindStagedLaunchIni`: the staged launch.ini the bootstrap installs at the stick's root.
pub fn find_staged_launch_ini(
    staged: &[(Artifact, PathBuf)],
    bootstrap_id: &str,
) -> Result<Option<PathBuf>> {
    let Some(index) = staged_index(staged, bootstrap_id) else {
        return Ok(None);
    };
    let (bootstrap, staging) = &staged[index];
    let mut candidates: Vec<PathBuf> = Vec::new();
    let mut add = |candidate: PathBuf| -> Result<()> {
        if candidate.is_file() {
            let candidate = full_path(&candidate)?;
            let text = candidate.to_string_lossy().into_owned();
            let seen = candidates.iter().any(|existing| {
                let existing = existing.to_string_lossy();
                if cfg!(windows) {
                    ordinal_ignore_case_eq(&existing, &text)
                } else {
                    existing == text
                }
            });
            if !seen {
                candidates.push(candidate);
            }
        }
        Ok(())
    };
    for operation in &bootstrap.operations {
        if operation.kind == OperationKind::CopyFile
            && ordinal_ignore_case_eq(
                &normalize_relative_path(&operation.destination)?,
                "launch.ini",
            )
        {
            add(resolve_staged_source(staging, operation)?)?;
        } else if operation.kind == OperationKind::CopyDirectory
            && normalize_relative_path(&operation.destination)? == "."
        {
            add(resolve_staged_source(staging, operation)?.join("launch.ini"))?;
        }
    }
    ensure!(
        candidates.len() <= 1,
        "Multiple staged launch.ini candidates were found for {}: {}",
        bootstrap.name,
        candidates
            .iter()
            .map(|candidate| candidate.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(candidates.into_iter().next())
}

/// `ConfigureStagedLaunchAsync`: points the staged launch.ini at the default homebrew before
/// planning, so the plan copies the configured file. `false` when the bootstrap has none.
pub fn configure_staged_launch(
    staged: &[(Artifact, PathBuf)],
    bootstrap_id: &str,
    launch: &Homebrew,
    default_xbox_path: &str,
) -> Result<bool> {
    let validated = validate_staged_entry_point(staged, launch)?;
    let suffix = validated.replace('/', "\\");
    ensure!(
        ordinal_fold(default_xbox_path).ends_with(&ordinal_fold(&suffix)),
        "The launch path {default_xbox_path} does not match the planned install path {validated}."
    );
    let Some(ini) = find_staged_launch_ini(staged, bootstrap_id)? else {
        return Ok(false);
    };
    update_default(&ini, default_xbox_path)
}

pub fn update_default(path: &Path, default_xbox_path: &str) -> Result<bool> {
    validate_default_path(default_xbox_path)?;
    if !path.is_file() {
        return Ok(false);
    }
    let original = fs::read(path)?;
    let output = update_bytes(&original, default_xbox_path)?;
    fs::write(path, output)?;
    Ok(true)
}

fn decode(bytes: &[u8]) -> Result<(String, Encoding, usize)> {
    let (encoding, preamble) = if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        (Encoding::Utf8, 3)
    } else if bytes.starts_with(&[0xff, 0xfe]) {
        (Encoding::Utf16Le, 2)
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        (Encoding::Utf16Be, 2)
    } else if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok((text.into(), Encoding::Utf8, 0));
    } else {
        return Ok((
            bytes.iter().copied().map(char::from).collect(),
            Encoding::Latin1,
            0,
        ));
    };
    let body = &bytes[preamble..];
    let text = match encoding {
        Encoding::Utf8 => String::from_utf8(body.to_vec())?,
        Encoding::Utf16Le | Encoding::Utf16Be => {
            if !body.len().is_multiple_of(2) {
                bail!("Invalid UTF-16 data in launch.ini.");
            }
            let units: Vec<u16> = body
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| {
                    if matches!(encoding, Encoding::Utf16Le) {
                        u16::from_le_bytes([pair[0], pair[1]])
                    } else {
                        u16::from_be_bytes([pair[0], pair[1]])
                    }
                })
                .collect();
            String::from_utf16(&units)?
        }
        Encoding::Latin1 => body.iter().copied().map(char::from).collect(),
    };
    Ok((text, encoding, preamble))
}

fn split_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut result = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if !matches!(bytes[index], b'\r' | b'\n') {
            index += 1;
            continue;
        }
        result.push(text[start..index].into());
        if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
            index += 1;
        }
        index += 1;
        start = index;
    }
    if start < text.len() {
        result.push(text[start..].into());
    }
    result
}

pub fn update_bytes(original: &[u8], default_xbox_path: &str) -> Result<Vec<u8>> {
    validate_default_path(default_xbox_path)?;
    let (text, encoding, preamble) =
        decode(original).map_err(|error| anyhow::Error::new(DecodeError(format!("{error:#}"))))?;
    let line_ending = match text.find(['\r', '\n']) {
        Some(index) if text[index..].starts_with("\r\n") => "\r\n",
        Some(index) if text.as_bytes()[index] == b'\r' => "\r",
        Some(_) => "\n",
        None => "\r\n",
    };
    let final_newline = text.ends_with(['\r', '\n']);
    let mut lines = split_lines(&text);
    let mut paths_start = None;
    for (index, line) in lines.iter().enumerate() {
        if line.trim().eq_ignore_ascii_case("[Paths]") {
            if paths_start.is_some() {
                bail!("launch.ini contains more than one [Paths] section.");
            }
            paths_start = Some(index);
        }
    }
    if let Some(start) = paths_start {
        let end = (start + 1..lines.len())
            .find(|&index| {
                let candidate = lines[index].trim();
                candidate.starts_with('[') && candidate.ends_with(']') && candidate.len() >= 2
            })
            .unwrap_or(lines.len());
        let mut default = None;
        for (index, line) in lines.iter().enumerate().take(end).skip(start + 1) {
            let trimmed = line.trim_start();
            if trimmed.starts_with([';', '#']) {
                continue;
            }
            if trimmed
                .split_once('=')
                .is_some_and(|(key, _)| key.trim().eq_ignore_ascii_case("Default"))
            {
                if default.is_some() {
                    bail!("launch.ini contains more than one Default entry in [Paths].");
                }
                default = Some(index);
            }
        }
        if let Some(index) = default {
            let indentation = &lines[index][..lines[index].len() - lines[index].trim_start().len()];
            lines[index] = format!("{indentation}Default = {default_xbox_path}");
        } else {
            lines.insert(end, format!("Default = {default_xbox_path}"));
        }
    } else {
        if lines.last().is_some_and(|line| !line.is_empty()) {
            lines.push(String::new());
        }
        lines.push("[Paths]".into());
        lines.push(format!("Default = {default_xbox_path}"));
    }
    let mut updated = lines.join(line_ending);
    if final_newline && !updated.ends_with(line_ending) {
        updated.push_str(line_ending);
    }
    let mut output = original[..preamble].to_vec();
    match encoding {
        Encoding::Utf8 => output.extend_from_slice(updated.as_bytes()),
        Encoding::Utf16Le => output.extend(updated.encode_utf16().flat_map(u16::to_le_bytes)),
        Encoding::Utf16Be => output.extend(updated.encode_utf16().flat_map(u16::to_be_bytes)),
        Encoding::Latin1 => output.extend(
            updated
                .encode_utf16()
                .map(|character| u8::try_from(character).unwrap_or(b'?')),
        ),
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_comments_sections_and_indentation_and_rejects_ambiguity() -> Result<()> {
        let input = b"[Paths]\r\n; Default = ignored\r\n  Default = old\r\n[Plugins]\r\nplugin1 = a.xex\r\n";
        assert_eq!(update_bytes(input, "Usb:\\Apps\\Aurora\\Aurora.xex")?, b"[Paths]\r\n; Default = ignored\r\n  Default = Usb:\\Apps\\Aurora\\Aurora.xex\r\n[Plugins]\r\nplugin1 = a.xex\r\n");
        assert!(update_bytes(b"[Paths]\nDefault = a\nDefault = b\n", "x").is_err());
        assert!(update_bytes(b"[Paths]\n[paths]\n", "x").is_err());
        assert!(update_bytes(b"", "Usb:\\a;b.xex").is_err());
        Ok(())
    }
    #[test]
    fn appends_missing_sections_and_normalizes_mixed_line_endings() -> Result<()> {
        assert_eq!(update_bytes(b"", "x")?, b"[Paths]\r\nDefault = x");
        assert_eq!(
            update_bytes(b"[Plugins]\nplugin1 = x\n", "x")?,
            b"[Plugins]\nplugin1 = x\n\n[Paths]\nDefault = x\n"
        );
        assert_eq!(
            update_bytes(b"[Paths]\r\n;comment\n[Other]\rfoo", "x")?,
            b"[Paths]\r\n;comment\r\nDefault = x\r\n[Other]\r\nfoo"
        );
        assert_eq!(
            update_bytes(b"[Paths]\rDefault = y", "x")?,
            b"[Paths]\rDefault = x"
        );
        Ok(())
    }
    #[test]
    fn preserves_all_supported_encodings_and_rejects_malformed_bom() -> Result<()> {
        for big_endian in [false, true] {
            let mut original = if big_endian {
                vec![0xfe, 0xff]
            } else {
                vec![0xff, 0xfe]
            };
            original.extend(
                "[Paths]\nDefault = old\né😀"
                    .encode_utf16()
                    .flat_map(|unit| {
                        if big_endian {
                            unit.to_be_bytes()
                        } else {
                            unit.to_le_bytes()
                        }
                    }),
            );
            let output = update_bytes(&original, "Usb:\\x")?;
            let (decoded, _, _) = decode(&output)?;
            assert_eq!(decoded, "[Paths]\nDefault = Usb:\\x\né😀");
            assert_eq!(&output[..2], &original[..2]);
        }
        assert_eq!(
            update_bytes(b"\xef\xbb\xbf[Paths]\nDefault = old\n", "x")?,
            b"\xef\xbb\xbf[Paths]\nDefault = x\n"
        );
        assert_eq!(
            update_bytes(b"; caf\xe9\n[Paths]\nDefault = old", "x")?,
            b"; caf\xe9\n[Paths]\nDefault = x"
        );
        assert!(update_bytes(&[0xff, 0xfe, 0x01], "x").is_err());
        assert!(update_bytes(&[0xef, 0xbb, 0xbf, 0xff], "x").is_err());
        assert!(update_bytes(&[0xff, 0xfe, 0x00, 0xd8], "x").is_err());
        Ok(())
    }
    #[test]
    fn missing_file_is_not_created() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("launch.ini");
        assert!(!update_default(&path, "Usb:\\x")?);
        assert!(!path.exists());
        Ok(())
    }
}
