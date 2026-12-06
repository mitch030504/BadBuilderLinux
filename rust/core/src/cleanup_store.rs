//! `PendingCleanupStore`: a prepared USB that still needs finalizing, kept across runs so a failed
//! cleanup can be retried from the main menu.
use crate::disks::{DiskIdentity, PreparedTarget};
use crate::paths::{cache_root, full_path};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

const FILE_NAME: &str = "pending-cleanup.json";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Record {
    device_path: Option<String>,
    fingerprint: Option<String>,
    model: Option<String>,
    serial: Option<String>,
    wwn: Option<String>,
    size_bytes: i64,
    transport: Option<String>,
    mount_root: Option<String>,
    cleanup_token: Option<String>,
    backend: Option<String>,
    requires_finalize: bool,
}
impl Default for Record {
    fn default() -> Self {
        Self {
            device_path: None,
            fingerprint: None,
            model: None,
            serial: None,
            wwn: None,
            size_bytes: 0,
            transport: None,
            mount_root: None,
            cleanup_token: None,
            backend: None,
            requires_finalize: true,
        }
    }
}

/// The record beside the download cache.
pub fn default_path() -> Result<PathBuf> {
    Ok(cache_root()?.join(FILE_NAME))
}

/// Replaces the record atomically: a temporary file in the same folder, flushed to disk, then
/// moved over the old one.
pub fn save(target: &PreparedTarget, path: Option<&Path>) -> Result<()> {
    let target_path = full_path(&match path {
        Some(path) => path.to_path_buf(),
        None => default_path()?,
    })?;
    let directory = target_path
        .parent()
        .filter(|directory| !directory.as_os_str().is_empty())
        .context("The pending cleanup record needs a directory.")?;
    fs::create_dir_all(directory)?;
    let file_name = target_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temporary = directory.join(format!(
        ".{file_name}.{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    let record = Record {
        device_path: Some(target.identity.device_path.clone()),
        fingerprint: Some(target.identity.fingerprint.clone()),
        model: Some(target.identity.model.clone()),
        serial: target.identity.serial.clone(),
        wwn: target.identity.wwn.clone(),
        size_bytes: i64::try_from(target.identity.size_bytes).unwrap_or(i64::MAX),
        transport: target.identity.transport.clone(),
        mount_root: Some(target.mount_root.to_string_lossy().into_owned()),
        cleanup_token: Some(target.cleanup_token.clone()),
        backend: Some(target.backend.clone()),
        requires_finalize: target.requires_finalize,
    };
    let written = (|| -> Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        serde_json::to_writer(&mut file, &record)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, &target_path)?;
        Ok(())
    })();
    // A leftover temporary file must not mask the original failure.
    let _ = fs::remove_file(&temporary);
    written
}

fn is_hex(value: Option<&str>, length: usize) -> bool {
    value.is_some_and(|value| value.len() == length && value.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn blank(value: Option<&str>) -> bool {
    value.is_none_or(|value| value.trim().is_empty())
}

/// The saved target, or nothing when there is none or it cannot be read: a corrupt record must
/// not stop the app from starting.
pub fn try_load(path: Option<&Path>) -> Option<PreparedTarget> {
    let path = match path {
        Some(path) => path.to_path_buf(),
        None => default_path().ok()?,
    };
    if !path.is_file() {
        return None;
    }
    let text = fs::read(&path).ok()?;
    let record: Record = serde_json::from_slice::<Option<Record>>(&text).ok()??;
    if !is_hex(record.fingerprint.as_deref(), 64)
        || !is_hex(record.cleanup_token.as_deref(), 32)
        || blank(record.device_path.as_deref())
        || blank(record.mount_root.as_deref())
    {
        return None;
    }
    let model = record
        .model
        .filter(|model| !model.trim().is_empty())
        .unwrap_or_else(|| "Unknown disk".into());
    Some(PreparedTarget {
        mount_root: PathBuf::from(record.mount_root?),
        identity: DiskIdentity {
            fingerprint: record.fingerprint?,
            device_path: record.device_path?,
            model,
            serial: record.serial,
            wwn: record.wwn,
            size_bytes: u64::try_from(record.size_bytes).unwrap_or_default(),
            transport: record.transport,
        },
        backend: record.backend.unwrap_or_default(),
        cleanup_token: record.cleanup_token?,
        requires_finalize: record.requires_finalize,
    })
}

pub fn clear(path: Option<&Path>) -> Result<()> {
    let path = match path {
        Some(path) => path.to_path_buf(),
        None => default_path()?,
    };
    if path.is_file() {
        fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn target() -> PreparedTarget {
        PreparedTarget {
            mount_root: "/run/badbuilder/1000/abc".into(),
            identity: DiskIdentity {
                fingerprint: "A".repeat(64),
                device_path: "/dev/sdb".into(),
                model: "Cruzer".into(),
                serial: Some("S".into()),
                wwn: None,
                size_bytes: 2_000_000_000,
                transport: Some("usb".into()),
            },
            backend: "linux".into(),
            cleanup_token: "b".repeat(32),
            requires_finalize: true,
        }
    }
    #[test]
    fn round_trips_and_clears() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("nested/pending-cleanup.json");
        assert!(try_load(Some(&path)).is_none());
        save(&target(), Some(&path))?;
        let loaded = try_load(Some(&path)).context("saved record")?;
        assert_eq!(loaded.identity, target().identity);
        assert_eq!(loaded.mount_root, target().mount_root);
        assert_eq!(fs::read_dir(path.parent().context("parent")?)?.count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        }
        clear(Some(&path))?;
        assert!(!path.exists());
        clear(Some(&path))?;
        Ok(())
    }
    #[test]
    fn corrupt_or_incomplete_records_are_absent() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("pending-cleanup.json");
        for text in [
            "not json",
            "null",
            "{}",
            r#"{"devicePath":"/dev/sdb","fingerprint":"zz","cleanupToken":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","mountRoot":"/m"}"#,
        ] {
            fs::write(&path, text)?;
            assert!(try_load(Some(&path)).is_none(), "{text}");
        }
        fs::write(
            &path,
            format!(
                r#"{{"devicePath":"/dev/sdb","fingerprint":"{}","cleanupToken":"{}","mountRoot":"/m","model":" "}}"#,
                "a".repeat(64),
                "B".repeat(32)
            ),
        )?;
        let loaded = try_load(Some(&path)).context("minimal record")?;
        assert_eq!(loaded.identity.model, "Unknown disk");
        assert!(loaded.requires_finalize);
        Ok(())
    }
}
