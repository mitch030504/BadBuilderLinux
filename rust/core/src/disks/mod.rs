//! Platform disk inventory, identity checks and privileged preparation.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
pub mod formatter;
pub mod inventory;
pub mod windows;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumeInfo {
    pub device_path: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub file_system: Option<String>,
    pub label: Option<String>,
    pub mount_points: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiskIdentity {
    pub fingerprint: String,
    pub device_path: String,
    pub model: String,
    pub serial: Option<String>,
    pub wwn: Option<String>,
    pub size_bytes: u64,
    pub transport: Option<String>,
}
impl DiskIdentity {
    /// Signed-size variant for comparison with the reference's pure fingerprint function.
    pub fn fingerprint_signed(
        device_path: &str,
        model: Option<&str>,
        serial: Option<&str>,
        wwn: Option<&str>,
        size_bytes: i64,
        transport: Option<&str>,
    ) -> Result<String> {
        let norm = |s: Option<&str>| {
            s.map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let model = norm(model).unwrap_or_else(|| "Unknown disk".into());
        let serial = norm(serial);
        let wwn = norm(wwn);
        let transport = norm(transport).map(|s| crate::paths::lowercase_invariant(&s));
        let discriminator = if let Some(value) = wwn.as_ref().or(serial.as_ref()) {
            value.clone()
        } else {
            crate::paths::full_path(Path::new(device_path))?
                .to_string_lossy()
                .into_owned()
        };
        let material = [
            model,
            serial.unwrap_or_default(),
            wwn.unwrap_or_default(),
            size_bytes.to_string(),
            transport.unwrap_or_default(),
            discriminator,
        ]
        .join("\n");
        Ok(hex::encode_upper(Sha256::digest(material.as_bytes())))
    }
    pub fn create(
        device_path: &str,
        model: Option<&str>,
        serial: Option<&str>,
        wwn: Option<&str>,
        size_bytes: u64,
        transport: Option<&str>,
        stable_id: Option<&str>,
    ) -> Result<Self> {
        let norm = |s: Option<&str>| {
            s.map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let model = norm(model).unwrap_or_else(|| "Unknown disk".into());
        let serial = norm(serial);
        let wwn = norm(wwn);
        let transport = norm(transport).map(|s| crate::paths::lowercase_invariant(&s));
        let discriminator = wwn
            .clone()
            .or_else(|| serial.clone())
            .or_else(|| norm(stable_id))
            .unwrap_or(
                crate::paths::full_path(Path::new(device_path))?
                    .to_string_lossy()
                    .into_owned(),
            );
        let material = [
            model.clone(),
            serial.clone().unwrap_or_default(),
            wwn.clone().unwrap_or_default(),
            size_bytes.to_string(),
            transport.clone().unwrap_or_default(),
            discriminator,
        ]
        .join("\n");
        Ok(Self {
            fingerprint: hex::encode_upper(Sha256::digest(material.as_bytes())),
            device_path: device_path.into(),
            model,
            serial,
            wwn,
            size_bytes,
            transport,
        })
    }
    pub fn is_exact_match(&self, other: &Self) -> bool {
        self.fingerprint == other.fingerprint
            && if cfg!(windows) {
                self.device_path.eq_ignore_ascii_case(&other.device_path)
            } else {
                self.device_path == other.device_path
            }
            && self.model == other.model
            && self.serial == other.serial
            && self.wwn == other.wwn
            && self.size_bytes == other.size_bytes
            && self
                .transport
                .as_deref()
                .map(crate::paths::lowercase_invariant)
                == other
                    .transport
                    .as_deref()
                    .map(crate::paths::lowercase_invariant)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    pub identity: DiskIdentity,
    pub is_removable: bool,
    pub is_hot_plug: bool,
    pub is_read_only: bool,
    pub volumes: Vec<VolumeInfo>,
}
impl DiskInfo {
    pub fn device_path(&self) -> &str {
        &self.identity.device_path
    }
    pub fn name(&self) -> &str {
        &self.identity.model
    }
    pub fn size(&self) -> u64 {
        self.identity.size_bytes
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedTarget {
    pub mount_root: PathBuf,
    pub identity: DiskIdentity,
    pub backend: String,
    pub cleanup_token: String,
    pub requires_finalize: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinalizeResult {
    pub success: bool,
    pub still_mounted: bool,
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hardware_fingerprint_survives_replug_but_exact_match_does_not() -> Result<()> {
        let a = DiskIdentity::create(
            "/dev/sdb",
            Some("USB"),
            Some("SERIAL"),
            None,
            1_000_000,
            Some("usb"),
            None,
        )?;
        let b = DiskIdentity::create(
            "/dev/sdc",
            Some("USB"),
            Some("SERIAL"),
            None,
            1_000_000,
            Some("usb"),
            None,
        )?;
        assert_eq!(a.fingerprint, b.fingerprint);
        assert!(!a.is_exact_match(&b));
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelperRequest {
    pub operation: String,
    pub device: String,
    pub fingerprint: String,
    pub uid: u32,
    pub gid: u32,
    pub token: String,
    pub mount: Option<PathBuf>,
    pub workspace: PathBuf,
    pub cache: PathBuf,
}
fn expected_mount(uid: u32, token: &str) -> PathBuf {
    Path::new("/run/badbuilder")
        .join(uid.to_string())
        .join(token)
}
/// The helper's `SUDO_UID`/`SUDO_GID` check: `uint.TryParse` with no sign, spaces or separators.
pub fn sudo_id_matches(text: Option<&str>, expected: u32) -> bool {
    text.is_some_and(|text| {
        !text.is_empty()
            && text.bytes().all(|b| b.is_ascii_digit())
            && text.parse::<u32>().ok() == Some(expected)
    })
}
/// `LinuxDiskHelper.ParseRequest`: the cleanup token comes on standard input, never on the
/// command line where other users can read it.
pub fn parse_helper_request(args: &[String], token: Option<&str>) -> Result<HelperRequest> {
    ensure!(
        args.first()
            .is_some_and(|s| s == "prepare" || s == "finalize"),
        "The disk helper requires exactly one operation: prepare or finalize."
    );
    let allowed = [
        "--device",
        "--fingerprint",
        "--uid",
        "--gid",
        "--mount",
        "--workspace",
        "--cache",
    ];
    let mut values = HashMap::new();
    let mut i = 1;
    while i < args.len() {
        ensure!(
            i + 1 < args.len() && allowed.contains(&args[i].as_str()),
            "Unknown or incomplete disk-helper argument: {}",
            args[i]
        );
        ensure!(
            values
                .insert(args[i].as_str(), args[i + 1].as_str())
                .is_none(),
            "Duplicate disk-helper argument: {}",
            args[i]
        );
        i += 2;
    }
    let required = |name| -> Result<&str> {
        values
            .get(name)
            .copied()
            .filter(|s| !s.trim().is_empty())
            .with_context(|| format!("The disk helper requires {name}."))
    };
    let device = required("--device")?;
    let fingerprint = required("--fingerprint")?;
    let workspace = required("--workspace")?;
    let cache = required("--cache")?;
    ensure!(
        device.starts_with("/dev/") && Path::new(device).is_absolute(),
        "The disk-helper device must be an absolute /dev path."
    );
    ensure!(
        fingerprint.len() == 64 && fingerprint.bytes().all(|c| c.is_ascii_hexdigit()),
        "The disk-helper fingerprint is invalid."
    );
    let token = token.unwrap_or_default();
    ensure!(
        token.len() == 32 && token.bytes().all(|c| c.is_ascii_hexdigit()),
        "The disk-helper token must be supplied on standard input."
    );
    let number = |name, label| -> Result<u32> {
        let s = required(name)?;
        ensure!(
            s.bytes().all(|b| b.is_ascii_digit()),
            "The disk-helper caller {label} is invalid."
        );
        s.parse()
            .with_context(|| format!("The disk-helper caller {label} is invalid."))
    };
    let uid = number("--uid", "UID")?;
    ensure!(uid != 0, "The disk-helper caller UID is invalid.");
    let gid = number("--gid", "GID")?;
    let workspace = Path::new(workspace);
    let cache = Path::new(cache);
    ensure!(
        workspace.is_absolute() && cache.is_absolute(),
        "The disk-helper protected paths must be absolute."
    );
    let mount = values.get("--mount").copied();
    ensure!(
        args[0] != "finalize" || mount.is_some_and(|s| !s.trim().is_empty()),
        "The finalize operation requires --mount."
    );
    ensure!(
        args[0] != "prepare" || mount.is_none(),
        "The prepare operation does not accept --mount."
    );
    // The reference checks the supplied token's spelling before canonicalizing it.
    let expected = expected_mount(uid, token);
    if let Some(mount) = mount {
        ensure!(
            // An ordinal string comparison: a trailing separator makes the paths differ.
            crate::paths::full_path(Path::new(mount))?.as_os_str() == expected.as_os_str(),
            "The finalize mount path does not match the caller and cleanup token."
        );
    }
    Ok(HelperRequest {
        operation: args[0].clone(),
        device: device.into(),
        fingerprint: fingerprint.to_ascii_uppercase(),
        uid,
        gid,
        token: token.to_ascii_lowercase(),
        mount: mount.map(|_| expected),
        workspace: crate::paths::full_path(workspace)?,
        cache: crate::paths::full_path(cache)?,
    })
}
