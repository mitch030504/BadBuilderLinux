//! The platform-independent parts of `WindowsDiskBackend`: they decide which device and volume
//! the Win32 calls act on, so they are compared with the original on any host.
use super::VolumeInfo;
use crate::paths::ordinal_ignore_case_eq;
use anyhow::{Result, bail};

/// `WindowsDiskBackend.ParseDiskIndex`: the number after the last `PhysicalDrive`, read as
/// `int.TryParse` does (surrounding whitespace and a sign allowed).
pub fn parse_disk_index(device_path: &str) -> Result<i32> {
    const MARKER: &str = "physicaldrive";
    let parsed = device_path
        .to_ascii_lowercase()
        .rfind(MARKER)
        .and_then(|offset| dotnet_int(&device_path[offset + MARKER.len()..]));
    match parsed {
        Some(index) => Ok(index),
        None => bail!("Unexpected Windows disk path: {device_path}"),
    }
}

/// `int.TryParse` with `NumberStyles.Integer`, which also ignores trailing NUL characters.
fn dotnet_int(text: &str) -> Option<i32> {
    let space = |c: char| matches!(c, '\u{9}'..='\u{d}' | ' ');
    let text = text.trim_end_matches('\0').trim_matches(space);
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let digits = digits.trim_start_matches('0');
    if digits.len() > 10 {
        return None;
    }
    let value: i64 = if digits.is_empty() {
        0
    } else {
        digits.parse().ok()?
    };
    i32::try_from(if negative { -value } else { value }).ok()
}

fn is_drive(text: &str) -> bool {
    let mut chars = text.chars();
    matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(letter), Some(':'), None) if letter.is_ascii_alphabetic()
    )
}

/// `WindowsDiskBackend.ToDevicePath`: the `\\.\` path that opens a volume access path.
pub fn to_device_path(access_path: &str) -> String {
    let trimmed = access_path.trim_end_matches(['\\', '/']);
    let prefix = r"\\?\Volume";
    let volume = trimmed
        .get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix));
    if volume {
        format!(r"\\.\{}", &trimmed[4..])
    } else {
        format!(r"\\.\{trimmed}")
    }
}

/// `WindowsDiskBackend.SelectPreparedDriveLetter`: the drive root of the one FAT32 BADUPDATE
/// volume, or nothing while Windows has not assigned it yet. WMI can lag behind the formatter, so
/// only a filesystem or label Windows actually reports is checked.
pub fn select_prepared_drive_letter(volumes: &[VolumeInfo]) -> Result<Option<String>> {
    let volume = match volumes {
        [] => return Ok(None),
        [volume] => volume,
        _ => bail!(
            "The formatted disk exposes {} partitions; exactly one FAT32 BADUPDATE volume is required.",
            volumes.len()
        ),
    };
    if let Some(file_system) = volume.file_system.as_deref().map(str::trim)
        && !file_system.is_empty()
        && !ordinal_ignore_case_eq(file_system, "FAT32")
    {
        bail!("The formatted volume reports filesystem '{file_system}' instead of FAT32.");
    }
    if let Some(label) = volume.label.as_deref().map(str::trim)
        && !label.is_empty()
        && !ordinal_ignore_case_eq(label, "BADUPDATE")
    {
        bail!("The formatted volume reports label '{label}' instead of BADUPDATE.");
    }
    let roots: Vec<String> = volume
        .mount_points
        .iter()
        .map(|mount| mount.trim_end_matches(['\\', '/']))
        .filter(|mount| is_drive(mount))
        .map(|mount| format!("{}:\\", mount[..1].to_ascii_uppercase()))
        .collect();
    if volume.mount_points.len() > 1 {
        bail!(
            "The formatted volume exposes {} mount points; exactly one drive letter is required.",
            volume.mount_points.len()
        );
    }
    Ok(match roots.as_slice() {
        [root] => Some(root.clone()),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn volume(fs: Option<&str>, label: Option<&str>, mounts: &[&str]) -> VolumeInfo {
        VolumeInfo {
            device_path: "Disk #1, Partition #0".into(),
            kind: "part".into(),
            file_system: fs.map(str::to_owned),
            label: label.map(str::to_owned),
            mount_points: mounts.iter().map(|m| (*m).to_owned()).collect(),
        }
    }
    #[test]
    fn disk_indexes_parse_like_int_try_parse() {
        assert_eq!(parse_disk_index(r"\\.\PHYSICALDRIVE3").ok(), Some(3));
        assert_eq!(parse_disk_index(r"\\.\PhysicalDrive -1 ").ok(), Some(-1));
        assert_eq!(parse_disk_index("physicaldrive+0012").ok(), Some(12));
        assert_eq!(parse_disk_index("PhysicalDrive3 \0\0").ok(), Some(3));
        assert!(parse_disk_index("PhysicalDrive3\0 ").is_err());
        assert!(parse_disk_index(r"\\.\PhysicalDrive").is_err());
        assert!(parse_disk_index("PhysicalDrive99999999999").is_err());
        assert!(parse_disk_index(r"\\.\Disk3").is_err());
    }
    #[test]
    fn device_paths_cover_letters_and_volume_guids() {
        assert_eq!(to_device_path("E:\\"), r"\\.\E:");
        assert_eq!(to_device_path(r"\\?\Volume{abc}\"), r"\\.\Volume{abc}");
        assert_eq!(to_device_path("C:/mnt/x/"), r"\\.\C:/mnt/x");
    }
    #[test]
    fn exactly_one_badupdate_volume_with_one_letter() -> Result<()> {
        assert_eq!(select_prepared_drive_letter(&[])?, None);
        assert_eq!(
            select_prepared_drive_letter(&[volume(Some("FAT32"), Some("BADUPDATE"), &["e:\\"])])?,
            Some("E:\\".into())
        );
        assert_eq!(
            select_prepared_drive_letter(&[volume(None, None, &[])])?,
            None
        );
        assert!(select_prepared_drive_letter(&[volume(Some("NTFS"), None, &["E:\\"])]).is_err());
        assert!(select_prepared_drive_letter(&[volume(None, Some("OTHER"), &["E:\\"])]).is_err());
        assert!(select_prepared_drive_letter(&[volume(None, None, &["E:\\", "F:\\"])]).is_err());
        assert!(
            select_prepared_drive_letter(&[volume(None, None, &[]), volume(None, None, &[])])
                .is_err()
        );
        Ok(())
    }
}
