use anyhow::{Result, bail};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

pub fn normalize_relative_path(path: &str) -> Result<String> {
    if path.chars().all(char::is_whitespace) {
        bail!("A relative path is empty.");
    }
    let normalized = path.replace('\\', "/");
    let bytes = normalized.as_bytes();
    if normalized.starts_with('/')
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
    {
        bail!("A rooted path is not allowed: {path}");
    }
    let mut components = Vec::new();
    for component in normalized.split('/').filter(|part| !part.is_empty()) {
        if component == "." {
            continue;
        }
        if component == ".." {
            bail!("A path attempts to leave its root: {path}");
        }
        components.push(component);
    }
    Ok(if components.is_empty() {
        ".".into()
    } else {
        components.join("/")
    })
}

pub fn full_path(path: &Path) -> Result<PathBuf> {
    if path.as_os_str().is_empty() {
        bail!("The value cannot be an empty string. (Parameter 'path')");
    }
    if path.to_string_lossy().contains('\0') {
        bail!("Null character in path. (Parameter 'path')");
    }
    let absolute = std::path::absolute(path)?;
    let mut output = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                output.pop();
            }
            other => output.push(other.as_os_str()),
        }
    }
    if path
        .as_os_str()
        .to_string_lossy()
        .ends_with(if cfg!(windows) {
            &['/', '\\'][..]
        } else {
            &['/'][..]
        })
    {
        output.push("");
    }
    Ok(output)
}

/// `OrdinalIgnoreCase` folding: each character upper-cased on its own, never expanded.
pub fn ordinal_fold(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if matches!(character, '\u{0131}' | '\u{017f}') {
                return character;
            }
            let mut upper = character.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(first), None) => first,
                _ => character,
            }
        })
        .collect()
}

pub fn ordinal_ignore_case_eq(left: &str, right: &str) -> bool {
    ordinal_fold(left) == ordinal_fold(right)
}

/// Match .NET invariant per-character casing, which never expands a character.
pub fn lowercase_invariant(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            let mut lower = character.to_lowercase();
            match (lower.next(), lower.next()) {
                (Some(first), None) => first,
                _ => character,
            }
        })
        .collect()
}

pub fn is_within_root(root: &Path, candidate: &Path, case_sensitive: bool) -> Result<bool> {
    let root = full_path(root)?;
    let candidate = full_path(candidate)?;
    let root = root.to_string_lossy();
    let candidate = candidate.to_string_lossy();
    let separators: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };
    let root = root.trim_end_matches(separators);
    let (root, candidate) = if case_sensitive {
        (root.to_owned(), candidate.into_owned())
    } else {
        (ordinal_fold(root), ordinal_fold(&candidate))
    };
    Ok(candidate == root || candidate.starts_with(&format!("{root}{}", std::path::MAIN_SEPARATOR)))
}

pub fn resolve_inside(root: &Path, relative_path: &str) -> Result<PathBuf> {
    let root = full_path(root)?;
    let normalized = normalize_relative_path(relative_path)?;
    let candidate = if normalized == "." {
        root.clone()
    } else {
        full_path(&root.join(normalized))?
    };
    if !is_within_root(&root, &candidate, !cfg!(windows))? {
        bail!("A path escapes its assigned root: {relative_path}");
    }
    Ok(candidate)
}

pub fn normalize_user_path(path: &str) -> String {
    path.trim().trim_matches(['"', '\'']).to_owned()
}

pub fn validate_identifier(value: &str) -> Result<String> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, b'-' | b'_'))
    {
        bail!("Invalid internal identifier: {value}");
    }
    Ok(value.to_owned())
}

fn reserved_fat_name(name: &str) -> bool {
    // Windows treats CON.tar.gz as the CON device: the stem is everything before the first dot.
    let stem = name.split_once('.').map_or(name, |(stem, _)| stem);
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && matches!(upper.as_bytes()[3], b'1'..=b'9'))
}
fn invalid_fat_character(character: char) -> bool {
    character < '\u{20}' || matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*')
}

/// Preserve the original C# UTF-16 truncation, including a possible lone surrogate.
/// The string convenience API uses the replacement behavior of UTF-8 filesystem encoding.
pub fn sanitize_fat_name_utf16(value: &str) -> Result<Vec<u16>> {
    let mut sanitized: String = value
        .trim()
        .chars()
        .map(|character| {
            if invalid_fat_character(character) || matches!(character, '/' | '\\' | ';' | '#') {
                '_'
            } else {
                character
            }
        })
        .collect();
    sanitized.truncate(sanitized.trim_end_matches([' ', '.']).len());
    if sanitized.chars().all(char::is_whitespace) {
        bail!("The name contains no FAT-compatible characters.");
    }
    if reserved_fat_name(&sanitized) {
        sanitized.insert(0, '_');
    }
    let mut units: Vec<u16> = sanitized.encode_utf16().collect();
    if units.len() > 120 {
        units.truncate(120);
        while units.last().is_some_and(|unit| matches!(*unit, 32 | 46)) {
            units.pop();
        }
    }
    // Truncation can turn a longer name into a reserved one.
    if reserved_fat_name(&String::from_utf16_lossy(&units)) {
        units.truncate(119);
        units.insert(0, u16::from(b'_'));
    }
    Ok(units)
}

pub fn sanitize_fat_name(value: &str) -> Result<String> {
    Ok(String::from_utf16_lossy(&sanitize_fat_name_utf16(value)?))
}

pub fn validate_fat_relative_path(relative_path: &str) -> Result<()> {
    let normalized = normalize_relative_path(relative_path)?;
    if normalized.encode_utf16().count() > 255 {
        bail!("Path is too long for FAT32: {relative_path}");
    }
    for component in normalized.split('/') {
        if component == "." {
            continue;
        }
        if component.encode_utf16().count() > 255
            || component.ends_with([' ', '.'])
            || component.chars().any(invalid_fat_character)
            || reserved_fat_name(component)
        {
            bail!("Path is not valid on FAT32: {relative_path}");
        }
    }
    Ok(())
}

pub fn compute_sha256(path: &Path) -> Result<String> {
    let mut input = fs::File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 81920];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(hex::encode_upper(digest.finalize()))
}

pub fn cache_root() -> Result<PathBuf> {
    if cfg!(windows) {
        let local = std::env::var_os("LOCALAPPDATA").ok_or_else(|| {
            anyhow::anyhow!("The local application data directory is unavailable.")
        })?;
        return full_path(&PathBuf::from(local).join("BadBuilder").join("Cache"));
    }
    cache_root_with(
        std::env::var_os("XDG_CACHE_HOME"),
        std::env::var_os("HOME"),
        std::env::home_dir,
    )
}

/// `AppPaths.GetCacheRoot` off Windows: an absolute `XDG_CACHE_HOME`, otherwise the home folder,
/// which is `HOME` unless it is unset or empty, then the account's passwd entry. As with
/// `Environment.GetFolderPath`, a home folder that does not exist is empty, which puts the cache
/// under the current folder.
pub fn cache_root_with(
    xdg: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
    passwd_home: impl FnOnce() -> Option<PathBuf>,
) -> Result<PathBuf> {
    if let Some(cache) = xdg.filter(|value| !value.to_string_lossy().trim().is_empty()) {
        let cache = PathBuf::from(cache);
        if cache.is_absolute() {
            return full_path(&cache.join("badbuilder"));
        }
    }
    let home = match home.filter(|value| !value.is_empty()) {
        Some(home) => PathBuf::from(home),
        None => passwd_home()
            .ok_or_else(|| anyhow::anyhow!("The user home directory is unavailable."))?,
    };
    let home = if home.is_dir() { home } else { PathBuf::new() };
    full_path(&home.join(".cache").join("badbuilder"))
}

/// `LinuxProtectedPaths.TryResolveRealPath`: the full path with every symbolic link along it
/// followed to its final target; a part that cannot be read is kept as it is.
pub fn resolve_real_path(path: &str) -> Option<String> {
    if path.trim().is_empty() {
        return None;
    }
    let full = full_path(Path::new(path)).ok()?;
    let mut current = PathBuf::new();
    for component in full.components() {
        current.push(component.as_os_str());
        if !matches!(component, std::path::Component::Normal(_)) {
            continue;
        }
        let mut hops = 0;
        while fs::symlink_metadata(&current).is_ok_and(|m| m.file_type().is_symlink()) && hops < 40
        {
            let Ok(target) = fs::read_link(&current) else {
                break;
            };
            let base = current.parent().map(Path::to_path_buf).unwrap_or_default();
            match full_path(&base.join(target)) {
                Ok(next) => current = next,
                Err(_) => break,
            }
            hops += 1;
        }
    }
    Some(current.to_string_lossy().into_owned())
}

/// `LinuxUserHome.ParsePasswdHome`: the home folder of `uid` in /etc/passwd text.
pub fn passwd_home(passwd: &str, uid: u32) -> Option<String> {
    for line in passwd.split('\n') {
        let entry = line.trim_end_matches('\r');
        if entry.is_empty() || entry.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = entry.split(':').collect();
        if fields.len() < 7 {
            continue;
        }
        let digits = !fields[2].is_empty() && fields[2].bytes().all(|b| b.is_ascii_digit());
        if digits && fields[2].parse::<u32>().ok() == Some(uid) {
            return (!fields[5].trim().is_empty()).then(|| fields[5].to_owned());
        }
    }
    None
}

/// `LinuxUserHome.ParsePasswdHomes`: every absolute home folder in /etc/passwd text.
pub fn passwd_homes(passwd: &str) -> Vec<String> {
    passwd
        .split('\n')
        .map(|line| line.trim_end_matches('\r'))
        .filter(|entry| !entry.is_empty() && !entry.starts_with('#'))
        .filter_map(|entry| {
            let fields: Vec<&str> = entry.split(':').collect();
            (fields.len() >= 7 && !fields[5].trim().is_empty() && fields[5].starts_with('/'))
                .then(|| fields[5].to_owned())
        })
        .collect()
}

/// Directories searched for commands when running as root, ignoring the caller's `PATH`.
pub const SYSTEM_SEARCH_PATH: [&str; 6] = [
    "/usr/sbin",
    "/usr/bin",
    "/sbin",
    "/bin",
    "/usr/local/sbin",
    "/usr/local/bin",
];

/// `ProcessRunner.ValidateExecutable`: an existing file with an execute bit that only its owner
/// can modify.
fn validate_executable(path: &Path) -> Result<PathBuf> {
    let Some(metadata) = fs::metadata(path).ok().filter(|m| m.is_file()) else {
        return Err(std::io::Error::other(format!(
            "Required command '{}' does not exist.",
            path.display()
        ))
        .into());
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode();
        if mode & 0o022 != 0 {
            return Err(std::io::Error::other(format!(
                "Required command '{}' is writable by other users and will not be executed.",
                path.display()
            ))
            .into());
        }
        if mode & 0o111 == 0 {
            return Err(std::io::Error::other(format!(
                "Required command '{}' is not executable.",
                path.display()
            ))
            .into());
        }
    }
    let _ = metadata;
    Ok(path.to_path_buf())
}

/// `ProcessRunner.RequireExecutable`: as root only the system directories; otherwise the absolute
/// `PATH` entries (a relative entry, `.` or an empty one, would let the working folder shadow a
/// system binary). The first file found must pass `validate_executable`.
pub fn find_executable(
    command: &str,
    path: Option<&std::ffi::OsStr>,
    system_only: bool,
) -> Result<PathBuf> {
    if Path::new(command).is_absolute() {
        return validate_executable(Path::new(command));
    }
    let directories: Vec<PathBuf> = if system_only {
        SYSTEM_SEARCH_PATH.iter().map(PathBuf::from).collect()
    } else {
        let separator = if cfg!(windows) { ';' } else { ':' };
        path.map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default()
            .split(separator)
            .filter(|entry| !entry.is_empty())
            .map(PathBuf::from)
            .filter(|entry| entry.is_absolute())
            .collect()
    };
    for directory in directories {
        let candidate = directory.join(command);
        if candidate.is_file() {
            return validate_executable(&candidate);
        }
    }
    Err(std::io::Error::other(format!(
        "Required command '{command}' is not installed or is not on a trusted PATH."
    ))
    .into())
}

/// `ProcessRunner.RequireSystemExecutable`: only the system directories.
pub fn find_system_executable(command: &str) -> Result<PathBuf> {
    for directory in SYSTEM_SEARCH_PATH {
        let candidate = Path::new(directory).join(command);
        if candidate.is_file() {
            return validate_executable(&candidate);
        }
    }
    Err(std::io::Error::other(format!(
        "Required command '{command}' is not installed in a system directory."
    ))
    .into())
}

pub fn create_run_root() -> Result<tempfile::TempDir> {
    Ok(tempfile::Builder::new()
        .prefix("BadBuilder-run-")
        .tempdir()?)
}

pub fn delete_run_root(run_root: &Path) -> Result<()> {
    let temporary_root = full_path(&std::env::temp_dir())?;
    let separators: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };
    // `Path.GetDirectoryName` of a path ending in a separator is the folder itself.
    if run_root.to_string_lossy().ends_with(separators) {
        bail!("Refusing to remove an unexpected staging path.");
    }
    let run_root = full_path(run_root)?;
    let valid_parent = run_root
        .parent()
        .map(|parent| {
            if cfg!(windows) {
                ordinal_fold(&parent.to_string_lossy())
                    == ordinal_fold(&temporary_root.to_string_lossy())
            } else {
                parent == temporary_root
            }
        })
        .unwrap_or(false);
    if !valid_parent
        || !run_root
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("BadBuilder-run-"))
    {
        bail!("Refusing to remove an unexpected staging path.");
    }
    if run_root.is_dir() {
        fs::remove_dir_all(run_root)?;
    }
    Ok(())
}

fn validate_xbox_device(device: &str) -> Result<()> {
    if device.is_empty()
        || !device
            .bytes()
            .all(|character| character.is_ascii_alphanumeric())
    {
        bail!("The Xbox device name is invalid. (Parameter 'device')");
    }
    Ok(())
}

fn xbox_complete_path(device: &str, normalized: &str) -> String {
    if normalized == "." {
        format!("{device}:\\")
    } else {
        format!("{device}:\\{}", normalized.replace('/', "\\"))
    }
}

/// `XboxPath.ValidateFatxPath`: a FAT path that also fits FATX (42-character components, 240
/// characters in all).
pub fn validate_fatx_path(device: &str, relative_path: &str) -> Result<String> {
    validate_xbox_device(device)?;
    let normalized = normalize_relative_path(relative_path)?;
    validate_fat_relative_path(&normalized)?;
    if normalized
        .split('/')
        .any(|component| component != "." && component.encode_utf16().count() > 42)
    {
        bail!("A FATX path component cannot be longer than 42 characters: {relative_path}");
    }
    let complete = xbox_complete_path(device, &normalized);
    if complete.encode_utf16().count() > 240 {
        bail!("A FATX path cannot be longer than 240 characters: {complete}");
    }
    Ok(complete)
}

pub fn xbox_combine(device: &str, relative_parts: &[&str]) -> Result<String> {
    validate_xbox_device(device)?;
    let combined = relative_parts
        .iter()
        .filter(|part| !part.chars().all(char::is_whitespace))
        .copied()
        .collect::<Vec<_>>()
        .join("/");
    let normalized = normalize_relative_path(&combined)?;
    validate_fat_relative_path(&normalized)?;
    Ok(xbox_complete_path(device, &normalized))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relative_normalization_preserves_text_and_rejects_escape() -> Result<()> {
        assert_eq!(
            normalize_relative_path("Apps\\.\\Aurora//Aurora.xex")?,
            "Apps/Aurora/Aurora.xex"
        );
        assert_eq!(normalize_relative_path(".//.")?, ".");
        assert_eq!(normalize_relative_path(" space /é😀")?, " space /é😀");
        for path in [
            "",
            "\u{85}\u{a0}",
            "../escape",
            "a/../b",
            "/root",
            "C:/windows",
            "\\\\server",
        ] {
            assert!(normalize_relative_path(path).is_err(), "{path:?}");
        }
        Ok(())
    }
    #[test]
    fn containment_uses_requested_case_rules_and_component_boundaries() -> Result<()> {
        let root = std::env::current_dir()?.join("Root");
        assert!(is_within_root(&root, &root.join("file"), true)?);
        assert!(!is_within_root(
            &root,
            &root.with_file_name("root").join("file"),
            true
        )?);
        assert!(is_within_root(
            &root,
            &root.with_file_name("root").join("file"),
            false
        )?);
        assert!(!is_within_root(
            &root,
            &root.with_file_name("RootSibling").join("file"),
            false
        )?);
        assert!(!is_within_root(&root, &root.join("../escape"), true)?);
        Ok(())
    }
    #[test]
    fn fat_names_count_utf16_units_and_keep_reserved_rules() -> Result<()> {
        assert_eq!(sanitize_fat_name(" CON.txt ")?, "_CON.txt");
        assert_eq!(sanitize_fat_name("a:b/c\\d?. ")?, "a_b_c_d_");
        assert_eq!(
            sanitize_fat_name(&"😀".repeat(61))?.encode_utf16().count(),
            120
        );
        let split_pair = format!("{}😀", "a".repeat(119));
        let units = sanitize_fat_name_utf16(&split_pair)?;
        assert_eq!(units.len(), 120);
        assert_eq!(units.last(), Some(&0xd83d));
        assert!(sanitize_fat_name(&split_pair)?.ends_with('\u{fffd}'));
        assert!(validate_fat_relative_path(&"😀".repeat(128)).is_err());
        for path in [
            "CON/file.txt",
            "folder/bad:name.txt",
            "folder/trailing.",
            "AUX.txt",
            "a\0b",
        ] {
            assert!(validate_fat_relative_path(path).is_err(), "{path:?}");
        }
        validate_fat_relative_path("Apps/é😀/COM0.txt")?;
        Ok(())
    }
    #[test]
    fn cleanup_refuses_unrelated_directory_and_hash_matches_sha256() -> Result<()> {
        let root = tempfile::tempdir()?;
        assert!(delete_run_root(root.path()).is_err());
        let file = root.path().join("sample");
        fs::write(&file, b"abc")?;
        assert_eq!(
            compute_sha256(&file)?,
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
        Ok(())
    }
    #[test]
    fn empty_path_entries_never_search_the_current_folder() {
        // cargo runs tests in the crate folder, where Cargo.toml exists.
        assert!(find_executable("Cargo.toml", Some(std::ffi::OsStr::new("::")), false).is_err());
        assert!(find_executable("Cargo.toml", Some(std::ffi::OsStr::new(".:src")), false).is_err());
        assert!(find_executable("Cargo.toml", None, false).is_err());
    }
    #[test]
    #[cfg(unix)]
    fn home_falls_back_to_the_passwd_entry_when_unset_or_empty() -> Result<()> {
        let home = tempfile::tempdir()?;
        let passwd = || Some(home.path().to_path_buf());
        let expected = home.path().join(".cache").join("badbuilder");
        assert_eq!(cache_root_with(None, None, passwd)?, expected);
        assert_eq!(cache_root_with(None, Some("".into()), passwd)?, expected);
        let other = tempfile::tempdir()?;
        assert_eq!(
            cache_root_with(Some("relative".into()), Some(other.path().into()), passwd)?,
            other.path().join(".cache").join("badbuilder")
        );
        // A home folder that does not exist leaves the cache under the current folder.
        assert_eq!(
            cache_root_with(None, Some("/no/such/home".into()), passwd)?,
            std::env::current_dir()?.join(".cache").join("badbuilder")
        );
        assert_eq!(
            cache_root_with(Some("/x/../c".into()), None, passwd)?,
            PathBuf::from("/c/badbuilder")
        );
        assert!(cache_root_with(None, None, || None).is_err());
        Ok(())
    }
}
