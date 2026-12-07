//! Complete copy planning before any destructive disk operation (`InstallService`).
use crate::archive::validate_layout;
use crate::disks::formatter::fat32_layout;
use crate::models::{Artifact, Operation, OperationKind};
use crate::paths::{
    full_path, is_within_root, normalize_relative_path, resolve_inside, validate_fat_relative_path,
};
use crate::runtime::check_cancelled;
use anyhow::{Context, Result, bail, ensure};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionKind {
    CreateDirectory,
    CopyFile,
    WriteFile,
    MoveFile,
}
#[derive(Debug, Clone)]
pub struct PlannedAction {
    pub kind: ActionKind,
    pub destination: String,
    pub source: Option<PathBuf>,
    pub contents: Vec<u8>,
    pub size: u64,
}
#[derive(Debug, Clone)]
pub struct InstallPlan {
    pub actions: Vec<PlannedAction>,
    pub required_bytes: u64,
}
/// The largest file FAT32 can hold.
const FAT32_MAX_FILE_SIZE: u64 = u32::MAX as u64;
const COPY_BUFFER: usize = 1024 * 1024;

/// `StringComparer.OrdinalIgnoreCase`: each UTF-16 unit upper-cased on its own.
fn folded(path: &str) -> String {
    path.chars()
        .flat_map(|c| {
            if c == '\u{0131}' || c == '\u{017f}' {
                vec![c]
            } else {
                let upper = c.to_uppercase().collect::<Vec<_>>();
                if upper.len() == 1 { upper } else { vec![c] }
            }
        })
        .collect()
}
fn utf16_len(value: &str) -> u64 {
    value.encode_utf16().count() as u64
}

/// A `HashSet<string>` with `OrdinalIgnoreCase`: the first spelling of each path, in the order
/// paths were added.
#[derive(Default)]
struct PathSet {
    order: Vec<String>,
    keys: HashSet<String>,
}
impl PathSet {
    fn insert(&mut self, path: &str) {
        if self.keys.insert(folded(path)) {
            self.order.push(path.to_owned());
        }
    }
    fn contains(&self, path: &str) -> bool {
        self.keys.contains(&folded(path))
    }
    fn overlaps(&self, other: &PathSet) -> bool {
        self.keys.iter().any(|key| other.keys.contains(key))
    }
    /// `Except`: the paths not in `other`, in this set's order.
    fn except(&self, other: &PathSet) -> Vec<&str> {
        self.order
            .iter()
            .filter(|path| !other.contains(path))
            .map(String::as_str)
            .collect()
    }
}

/// The planned destination files: a `Dictionary<string, long>` with `OrdinalIgnoreCase`. Entries
/// keep their first spelling, enumerate in slot order, and a removed slot is reused by the next
/// new path, as .NET's dictionary does.
#[derive(Default)]
struct Destinations {
    slots: Vec<Option<(String, u64)>>,
    index: HashMap<String, usize>,
    free: Vec<usize>,
}
impl Destinations {
    fn contains(&self, path: &str) -> bool {
        self.index.contains_key(&folded(path))
    }
    fn insert(&mut self, path: &str, size: u64) {
        let key = folded(path);
        if let Some(&slot) = self.index.get(&key) {
            if let Some(entry) = self.slots[slot].as_mut() {
                entry.1 = size;
            }
            return;
        }
        let entry = Some((path.to_owned(), size));
        let slot = match self.free.pop() {
            Some(slot) => {
                self.slots[slot] = entry;
                slot
            }
            None => {
                self.slots.push(entry);
                self.slots.len() - 1
            }
        };
        self.index.insert(key, slot);
    }
    fn remove(&mut self, path: &str) -> Option<u64> {
        let slot = self.index.remove(&folded(path))?;
        self.free.push(slot);
        self.slots[slot].take().map(|(_, size)| size)
    }
    fn iter(&self) -> impl Iterator<Item = (&str, u64)> {
        self.slots
            .iter()
            .flatten()
            .map(|(path, size)| (path.as_str(), *size))
    }
}

fn target_path(path: &str) -> Result<String> {
    let normalized = normalize_relative_path(path)?;
    validate_fat_relative_path(&normalized)?;
    Ok(normalized)
}
fn combine(root: &str, relative: &str) -> Result<String> {
    target_path(&if root == "." {
        relative.to_owned()
    } else {
        format!("{root}/{relative}")
    })
}
/// `InstallService.ResolveStagedSource`: a source inside the staging folder, where each
/// `<SUBFOLDER>` part stands for the one folder at that level.
pub fn resolve_staged_source(staging: &Path, operation: &Operation) -> Result<PathBuf> {
    ensure!(
        !staging.to_string_lossy().trim().is_empty(),
        "{:?} requires a staging root.",
        operation.kind
    );
    let relative = operation
        .source
        .as_deref()
        .with_context(|| format!("{:?} requires a source path.", operation.kind))?;
    let mut current = full_path(staging)?;
    for component in relative
        .replace('\\', "/")
        .split('/')
        .filter(|part| !part.is_empty())
    {
        match component {
            "." => continue,
            ".." => bail!("A staged source escapes its root: {relative}"),
            _ if component.eq_ignore_ascii_case("<SUBFOLDER>") => {
                let directories = fs::read_dir(&current)?
                    .collect::<std::io::Result<Vec<_>>>()?
                    .into_iter()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect::<Vec<_>>();
                ensure!(
                    directories.len() == 1,
                    "Expected exactly one subfolder inside {}.",
                    current.display()
                );
                current = directories[0].clone();
            }
            _ => current.push(component),
        }
    }
    let result = full_path(&current)?;
    ensure!(
        is_within_root(staging, &result, !cfg!(windows))?,
        "A staged source escapes its root: {relative}"
    );
    Ok(result)
}
/// `Directory.EnumerateDirectories` and `EnumerateFiles` with `AllDirectories`: breadth first,
/// each folder's entries in the order the filesystem lists them, so files are created, and FAT
/// directory entries written, in the original's order. Links are refused: extracted staging never
/// contains them.
pub(crate) fn enumerate_tree(root: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let mut directories = Vec::new();
    let mut files = Vec::new();
    let mut pending = std::collections::VecDeque::from([root.to_path_buf()]);
    while let Some(directory) = pending.pop_front() {
        for entry in fs::read_dir(&directory)? {
            check_cancelled()?;
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            ensure!(
                !kind.is_symlink(),
                "A staged source contains a link: {}",
                path.display()
            );
            if kind.is_dir() {
                directories.push(path.clone());
                pending.push_back(path);
            } else if kind.is_file() {
                files.push(path);
            } else {
                bail!("A staged source is not a regular file: {}", path.display());
            }
        }
    }
    Ok((directories, files))
}
fn add_destination(
    destinations: &mut Destinations,
    path: &str,
    size: u64,
    allow: bool,
) -> Result<bool> {
    let collided = destinations.contains(path);
    ensure!(
        allow || !collided,
        "Multiple artifacts would write the same FAT path: {path}"
    );
    destinations.insert(path, size);
    Ok(collided)
}
fn action(
    kind: ActionKind,
    destination: String,
    source: Option<PathBuf>,
    contents: Vec<u8>,
    size: u64,
) -> PlannedAction {
    PlannedAction {
        kind,
        destination,
        source,
        contents,
        size,
    }
}
fn path_set(paths: &[String]) -> Result<PathSet> {
    let mut set = PathSet::default();
    for path in paths {
        set.insert(&target_path(path)?);
    }
    Ok(set)
}
/// Overwrites an operation may make: required ones must collide with an earlier artifact, and
/// optional ones must at least be produced.
struct Overwrites {
    required: PathSet,
    optional: PathSet,
    matched: PathSet,
    produced: PathSet,
}
impl Overwrites {
    fn add(
        &mut self,
        destinations: &mut Destinations,
        path: &str,
        size: u64,
        allow_overwrite: bool,
    ) -> Result<()> {
        let required = self.required.contains(path);
        let optional = self.optional.contains(path);
        let collided = add_destination(
            destinations,
            path,
            size,
            allow_overwrite || required || optional,
        )?;
        if collided && required {
            self.matched.insert(path);
        }
        if optional {
            self.produced.insert(path);
        }
        Ok(())
    }
}
fn plan_operation(
    operation: &Operation,
    staging: &Path,
    actions: &mut Vec<PlannedAction>,
    destinations: &mut Destinations,
    allow_overwrite: bool,
) -> Result<()> {
    let destination = target_path(&operation.destination)?;
    let mut overwrites = Overwrites {
        required: path_set(&operation.allowed_overwrite)?,
        optional: path_set(&operation.optional_overwrite)?,
        matched: PathSet::default(),
        produced: PathSet::default(),
    };
    ensure!(
        !overwrites.optional.overlaps(&overwrites.required),
        "A path cannot be both a required and optional overwrite."
    );
    match operation.kind {
        OperationKind::CopyDirectory => {
            let source = resolve_staged_source(staging, operation)?;
            ensure!(
                source.is_dir(),
                "Expected staged directory was not found: {}",
                source.display()
            );
            actions.push(action(
                ActionKind::CreateDirectory,
                destination.clone(),
                None,
                vec![],
                0,
            ));
            let (directories, files) = enumerate_tree(&source)?;
            for directory in directories {
                let relative = directory
                    .strip_prefix(&source)?
                    .to_string_lossy()
                    .replace('\\', "/");
                actions.push(action(
                    ActionKind::CreateDirectory,
                    combine(&destination, &relative)?,
                    None,
                    vec![],
                    0,
                ));
            }
            for file in files {
                let relative = file
                    .strip_prefix(&source)?
                    .to_string_lossy()
                    .replace('\\', "/");
                let target = combine(&destination, &relative)?;
                let size = fs::metadata(&file)?.len();
                overwrites.add(destinations, &target, size, allow_overwrite)?;
                actions.push(action(
                    ActionKind::CopyFile,
                    target,
                    Some(file),
                    vec![],
                    size,
                ));
            }
        }
        OperationKind::CopyFile => {
            let source = resolve_staged_source(staging, operation)?;
            ensure!(
                source.is_file(),
                "Staged file not found: {}",
                source.display()
            );
            let size = fs::metadata(&source)?.len();
            overwrites.add(destinations, &destination, size, allow_overwrite)?;
            actions.push(action(
                ActionKind::CopyFile,
                destination,
                Some(source),
                vec![],
                size,
            ));
        }
        OperationKind::WriteFile => {
            let contents = operation
                .contents
                .as_deref()
                .unwrap_or_default()
                .as_bytes()
                .to_vec();
            let size = contents.len() as u64;
            overwrites.add(destinations, &destination, size, allow_overwrite)?;
            actions.push(action(
                ActionKind::WriteFile,
                destination,
                None,
                contents,
                size,
            ));
        }
        OperationKind::RenameFile => {
            let source = target_path(
                operation
                    .source
                    .as_deref()
                    .context("RenameFile requires a source path.")?,
            )?;
            let size = destinations.remove(&source).with_context(|| {
                format!("A rename source is not produced by the preflight plan: {source}")
            })?;
            overwrites.add(destinations, &destination, size, allow_overwrite)?;
            actions.push(action(
                ActionKind::MoveFile,
                destination,
                Some(PathBuf::from(source)),
                vec![],
                size,
            ));
        }
    }
    let unmatched = overwrites.required.except(&overwrites.matched);
    ensure!(
        unmatched.is_empty(),
        "The expected installation overwrite did not occur: {}",
        unmatched.join(", ")
    );
    let absent = overwrites.optional.except(&overwrites.produced);
    ensure!(
        absent.is_empty(),
        "The optional installation overlay source was not present: {}",
        absent.join(", ")
    );
    Ok(())
}
/// The parents of `path` from the nearest outwards, as `LastIndexOf('/')` walks them.
fn parents(path: &str) -> impl Iterator<Item = &str> {
    let mut end = path.len();
    std::iter::from_fn(move || {
        let index = path[..end].rfind('/').filter(|index| *index > 0)?;
        end = index;
        Some(&path[..index])
    })
}
fn validate_shape(actions: &[PlannedAction]) -> Result<()> {
    let mut directories = PathSet::default();
    let mut files = PathSet::default();
    for action in actions {
        if action.kind == ActionKind::CreateDirectory {
            directories.insert(&action.destination);
        } else {
            files.insert(&action.destination);
        }
    }
    for file in &files.order {
        ensure!(
            !directories.contains(file),
            "The installation plan treats the same FAT path as both a file and directory: {file}"
        );
        if let Some(parent) = parents(file).find(|parent| files.contains(parent)) {
            bail!("The installation plan places another file beneath file path: {parent}");
        }
    }
    for directory in directories.order.iter().filter(|d| *d != ".") {
        if let Some(parent) = parents(directory).find(|parent| files.contains(parent)) {
            bail!("The installation plan places another directory beneath file path: {parent}");
        }
    }
    Ok(())
}
fn parent_directory(path: &str) -> &str {
    match path.rfind('/') {
        Some(index) if index > 0 => &path[..index],
        _ => ".",
    }
}
fn file_name(path: &str) -> &str {
    path.rfind('/').map_or(path, |index| &path[index + 1..])
}
/// 32-byte directory entries a name takes: the short entry plus one long-name entry per 13 UTF-16
/// units.
fn entry_count(name: &str) -> u64 {
    1 + utf16_len(name).div_ceil(13)
}
fn add_directory_and_ancestors(path: &str, directories: &mut PathSet) {
    let mut current = path;
    while current != "." {
        directories.insert(current);
        current = parent_directory(current);
    }
}
/// `EstimateFat32UsedClusters`: the clusters every planned directory and file occupies on the
/// freshly formatted volume.
fn estimate_fat32_used_clusters(
    actions: &[PlannedAction],
    destinations: &Destinations,
    cluster_size: u64,
) -> Result<u64> {
    let overflow = || anyhow::anyhow!("Installation size overflow.");
    let mut directories = PathSet::default();
    directories.insert(".");
    for action in actions {
        if action.kind == ActionKind::CreateDirectory {
            add_directory_and_ancestors(&action.destination, &mut directories);
        }
    }
    for (file, _) in destinations.iter() {
        add_directory_and_ancestors(parent_directory(file), &mut directories);
    }
    let mut entries: HashMap<String, u64> = directories
        .order
        .iter()
        .map(|directory| (folded(directory), if directory == "." { 1 } else { 2 }))
        .collect();
    let mut count = |parent: &str, name: &str| -> Result<()> {
        let slot = entries
            .get_mut(&folded(parent))
            .context("The installation plan is missing a parent directory.")?;
        *slot = slot.checked_add(entry_count(name)).ok_or_else(overflow)?;
        Ok(())
    };
    for directory in directories.order.iter().filter(|d| *d != ".") {
        count(parent_directory(directory), file_name(directory))?;
    }
    for (file, _) in destinations.iter() {
        count(parent_directory(file), file_name(file))?;
    }
    let mut used = 0u64;
    for entry_count in entries.values() {
        // Every directory needs one more slot for the end-of-directory marker.
        let bytes = entry_count
            .checked_add(1)
            .and_then(|n| n.checked_mul(32))
            .ok_or_else(overflow)?;
        used = used
            .checked_add(bytes.div_ceil(cluster_size).max(1))
            .ok_or_else(overflow)?;
    }
    for (_, size) in destinations.iter() {
        used = used
            .checked_add(size.div_ceil(cluster_size))
            .ok_or_else(overflow)?;
    }
    Ok(used)
}
pub fn build_plan(
    artifacts: &[(Artifact, PathBuf)],
    extra: &[Operation],
    capacity: u64,
) -> Result<InstallPlan> {
    let mut actions = Vec::new();
    let mut destinations = Destinations::default();
    for (artifact, staging) in artifacts {
        check_cancelled()?;
        validate_layout(artifact, staging)?;
        ensure!(
            !artifact.operations.is_empty(),
            "{} has no installation operations.",
            artifact.name
        );
        for operation in &artifact.operations {
            plan_operation(operation, staging, &mut actions, &mut destinations, false)?;
        }
    }
    for operation in extra {
        plan_operation(
            operation,
            Path::new(""),
            &mut actions,
            &mut destinations,
            true,
        )?;
    }
    if let Some((path, size)) = destinations
        .iter()
        .find(|(_, size)| *size > FAT32_MAX_FILE_SIZE)
    {
        bail!(
            "The planned file exceeds the FAT32 maximum file size of {FAT32_MAX_FILE_SIZE} bytes: {path} ({size} bytes)."
        );
    }
    validate_shape(&actions)?;
    let required = match fat32_layout(capacity) {
        Some(layout) => {
            let cluster_size = layout.cluster_size.unsigned_abs();
            let total = layout.total_data_clusters.unsigned_abs();
            let used = estimate_fat32_used_clusters(&actions, &destinations, cluster_size)?;
            ensure!(
                used <= total,
                "The installation plan requires {used} FAT32 clusters, but the target disk only provides {total} data clusters."
            );
            // The formatted volume already owns the root directory cluster.
            (used - 1)
                .checked_mul(cluster_size)
                .context("Installation size overflow.")?
        }
        None => {
            // Only test targets have unsupported sizes; they keep the logical-size estimate.
            let logical = destinations.iter().try_fold(0u64, |sum, (_, n)| {
                sum.checked_add(n).context("Installation size overflow.")
            })?;
            let required = logical
                .checked_add((16 * 1024 * 1024).max(logical / 20))
                .context("Installation size overflow.")?;
            ensure!(
                required <= capacity,
                "The selected artifacts require at least {required} bytes, but the target disk has {capacity} bytes."
            );
            required
        }
    };
    Ok(InstallPlan {
        actions,
        required_bytes: required,
    })
}

/// `FileSystemSpace.IsMountPoint`: whether a filesystem is mounted exactly at `path`.
pub fn is_mount_point(path: &Path) -> bool {
    let Ok(full) = full_path(path) else {
        return false;
    };
    let separator = std::path::MAIN_SEPARATOR;
    let full = full.to_string_lossy();
    let full = full.trim_end_matches(separator);
    if cfg!(windows) {
        return ('A'..='Z').any(|letter| {
            let drive = format!("{letter}:{separator}");
            Path::new(&drive).is_dir()
                && drive.trim_end_matches(separator).eq_ignore_ascii_case(full)
        });
    }
    let Ok(mounts) = fs::read_to_string("/proc/self/mountinfo") else {
        return false;
    };
    mounts.lines().any(|line| {
        let fields: Vec<&str> = line.split(' ').collect();
        fields.len() >= 5 && unescape_mount_info(fields[4]).trim_end_matches('/') == full
    })
}
fn unescape_mount_info(value: &str) -> String {
    value
        .replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}
/// The automounter can unmount the volume mid-copy, and the writes then land on the directory
/// underneath. Success is never reported for that.
fn ensure_mounted(target: &Path, is_mount_point: &dyn Fn(&Path) -> bool) -> Result<()> {
    ensure!(
        is_mount_point(target),
        "The target {} is no longer a mounted filesystem. The USB drive was removed or unmounted; reconnect it and retry.",
        target.display()
    );
    Ok(())
}
/// `FileOptions.WriteThrough`: every write reaches the device before it returns.
fn create_write_through(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_SYNC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_WRITE_THROUGH: u32 = 0x8000_0000;
        options.custom_flags(FILE_FLAG_WRITE_THROUGH);
    }
    Ok(options.open(path)?)
}
pub(crate) fn ensure_file(path: &Path) -> Result<()> {
    ensure!(path.is_file(), "Staged file not found: {}", path.display());
    Ok(())
}
fn parent_of(path: &Path) -> Result<&Path> {
    path.parent().context("Destination has no parent.")
}
/// Runs the plan on the prepared target, which must stay a mounted filesystem throughout.
pub fn execute(plan: &InstallPlan, target: &Path) -> Result<()> {
    execute_with(plan, target, &is_mount_point)
}
pub fn execute_with(
    plan: &InstallPlan,
    target: &Path,
    is_mount_point: &dyn Fn(&Path) -> bool,
) -> Result<()> {
    ensure!(
        target.is_dir(),
        "The prepared target mount does not exist: {}",
        target.display()
    );
    ensure_mounted(target, is_mount_point)?;
    let available = fs2::available_space(target)?;
    ensure!(
        available >= plan.required_bytes,
        "The prepared target has {available} free bytes, but {} bytes are required.",
        plan.required_bytes
    );
    for action in &plan.actions {
        check_cancelled()?;
        let destination = resolve_inside(target, &action.destination)?;
        match action.kind {
            ActionKind::CreateDirectory => fs::create_dir_all(destination)?,
            ActionKind::CopyFile => {
                let source = action
                    .source
                    .as_ref()
                    .context("A planned file copy has no source.")?;
                ensure_file(source)?;
                fs::create_dir_all(parent_of(&destination)?)?;
                let mut input = File::open(source)?;
                ensure!(
                    input.metadata()?.len() == action.size,
                    "A staged source changed after preflight: {}",
                    source.display()
                );
                let mut output = create_write_through(&destination)?;
                let mut buffer = vec![0; COPY_BUFFER];
                let mut copied = 0u64;
                loop {
                    check_cancelled()?;
                    let read = input.read(&mut buffer)?;
                    if read == 0 {
                        break;
                    }
                    output.write_all(&buffer[..read])?;
                    copied += read as u64;
                }
                output.flush()?;
                output.sync_all()?;
                ensure!(
                    copied == action.size && output.metadata()?.len() == action.size,
                    "The staged source changed during the copy: {}",
                    source.display()
                );
            }
            ActionKind::WriteFile => {
                fs::create_dir_all(parent_of(&destination)?)?;
                let mut output = create_write_through(&destination)?;
                output.write_all(&action.contents)?;
                output.flush()?;
                output.sync_all()?;
                ensure!(
                    output.metadata()?.len() == action.contents.len() as u64,
                    "A planned file was not written completely: {}",
                    destination.display()
                );
            }
            ActionKind::MoveFile => {
                let relative = action
                    .source
                    .as_ref()
                    .context("A planned move has no source.")?
                    .to_string_lossy();
                let source = resolve_inside(target, &relative)?;
                ensure_file(&source)?;
                fs::create_dir_all(parent_of(&destination)?)?;
                fs::rename(source, destination)?;
            }
        }
    }
    ensure_mounted(target, is_mount_point)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Priority;
    fn op(destination: &str) -> Operation {
        Operation {
            kind: OperationKind::CopyDirectory,
            destination: destination.into(),
            source: Some(".".into()),
            contents: None,
            allowed_overwrite: vec![],
            optional_overwrite: vec![],
        }
    }
    fn artifact(id: &str, operation: Operation) -> Artifact {
        Artifact {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            destination: String::new(),
            source: None,
            operations: vec![operation],
            priority: Priority::Homebrew,
            local_archive: None,
            layout: None,
        }
    }
    #[test]
    fn complete_plan_copies_and_applies_explicit_overlay() -> Result<()> {
        let t = tempfile::tempdir()?;
        let first = t.path().join("first");
        let second = t.path().join("second");
        let target = t.path().join("target");
        for p in [&first, &second, &target] {
            fs::create_dir(p)?;
        }
        fs::write(first.join("same.bin"), "exploit")?;
        fs::write(second.join("same.bin"), "bootstrap")?;
        let mut overlay = op(".");
        overlay.allowed_overwrite = vec!["same.bin".into()];
        let plan = build_plan(
            &[
                (artifact("a", op(".")), first),
                (artifact("b", overlay), second),
            ],
            &[],
            128 * 1024 * 1024,
        )?;
        execute_with(&plan, &target, &|_| true)?;
        assert_eq!(fs::read_to_string(target.join("same.bin"))?, "bootstrap");
        Ok(())
    }
    #[test]
    fn rejects_collisions_missing_overlays_and_capacity() -> Result<()> {
        let t = tempfile::tempdir()?;
        fs::write(t.path().join("same.bin"), "bytes")?;
        let a = artifact("a", op("."));
        let b = artifact("b", op("."));
        assert!(
            build_plan(
                &[(a.clone(), t.path().into()), (b, t.path().into())],
                &[],
                128 * 1024 * 1024
            )
            .is_err()
        );
        let mut expected = op(".");
        expected.allowed_overwrite = vec!["absent.bin".into()];
        assert!(
            build_plan(
                &[(artifact("c", expected), t.path().into())],
                &[],
                128 * 1024 * 1024
            )
            .is_err()
        );
        assert!(build_plan(&[(a, t.path().into())], &[], 1).is_err());
        Ok(())
    }
    #[test]
    fn detects_staged_source_size_change() -> Result<()> {
        let t = tempfile::tempdir()?;
        let staging = t.path().join("staging");
        let target = t.path().join("target");
        fs::create_dir(&staging)?;
        fs::create_dir(&target)?;
        fs::write(staging.join("file.bin"), "old")?;
        let plan = build_plan(
            &[(artifact("a", op(".")), staging.clone())],
            &[],
            128 * 1024 * 1024,
        )?;
        fs::write(staging.join("file.bin"), "new bytes")?;
        assert!(execute_with(&plan, &target, &|_| true).is_err());
        assert!(!target.join("file.bin").exists());
        Ok(())
    }
    #[test]
    fn optional_overlays_may_collide_but_must_be_produced() -> Result<()> {
        let t = tempfile::tempdir()?;
        let first = t.path().join("first");
        let second = t.path().join("second");
        fs::create_dir(&first)?;
        fs::create_dir(&second)?;
        fs::write(first.join("same.bin"), "a")?;
        fs::write(second.join("same.bin"), "b")?;
        let mut overlay = op(".");
        overlay.optional_overwrite = vec!["same.bin".into()];
        build_plan(
            &[
                (artifact("a", op(".")), first.clone()),
                (artifact("b", overlay.clone()), second.clone()),
            ],
            &[],
            128 * 1024 * 1024,
        )?;
        overlay.optional_overwrite = vec!["Absent.bin".into()];
        let error = build_plan(
            &[(artifact("b", overlay.clone()), second.clone())],
            &[],
            128 * 1024 * 1024,
        )
        .err()
        .context("absent optional overlay")?;
        assert_eq!(
            error.to_string(),
            "The optional installation overlay source was not present: Absent.bin"
        );
        overlay.allowed_overwrite = vec!["absent.BIN".into()];
        let error = build_plan(&[(artifact("b", overlay), second)], &[], 128 * 1024 * 1024)
            .err()
            .context("overlapping overwrite kinds")?;
        assert_eq!(
            error.to_string(),
            "A path cannot be both a required and optional overwrite."
        );
        Ok(())
    }
    #[test]
    fn fat32_limits_file_size_and_counts_clusters() -> Result<()> {
        let t = tempfile::tempdir()?;
        let staging = t.path().join("staging");
        fs::create_dir_all(staging.join("Apps/Long Folder Name For Entries"))?;
        fs::write(
            staging.join("Apps/Long Folder Name For Entries/file.bin"),
            [0u8; 5000],
        )?;
        let plan = build_plan(
            &[(artifact("a", op(".")), staging.clone())],
            &[],
            16 * 1024 * 1024 * 1024,
        )?;
        // 8 KiB clusters at 16 GiB: Apps, the long folder and the file; the root cluster exists.
        assert_eq!(plan.required_bytes, 3 * 8192);
        let huge = File::create(staging.join("huge.bin"))?;
        huge.set_len(u64::from(u32::MAX) + 1)?;
        let error = build_plan(
            &[(artifact("a", op(".")), staging)],
            &[],
            16 * 1024 * 1024 * 1024,
        )
        .err()
        .context("oversized file")?;
        assert!(
            error
                .to_string()
                .contains("FAT32 maximum file size of 4294967295 bytes: huge.bin")
        );
        Ok(())
    }
    #[test]
    fn shape_errors_name_the_offending_parent() -> Result<()> {
        let mut write = op("Apps/tool");
        write.kind = OperationKind::WriteFile;
        write.source = None;
        let mut nested = write.clone();
        nested.destination = "apps/TOOL/inner.txt".into();
        let error = build_plan(&[], &[write.clone(), nested], 128 * 1024 * 1024)
            .err()
            .context("file beneath a file")?;
        assert_eq!(
            error.to_string(),
            "The installation plan places another file beneath file path: apps/TOOL"
        );
        Ok(())
    }
    #[test]
    fn refuses_a_target_that_is_not_or_stops_being_mounted() -> Result<()> {
        let t = tempfile::tempdir()?;
        let staging = t.path().join("staging");
        let target = t.path().join("target");
        fs::create_dir(&staging)?;
        fs::create_dir(&target)?;
        fs::write(staging.join("file.bin"), "bytes")?;
        let plan = build_plan(&[(artifact("a", op(".")), staging)], &[], 128 * 1024 * 1024)?;
        assert!(execute_with(&plan, &target, &|_| false).is_err());
        assert!(!target.join("file.bin").exists());
        let checks = std::cell::Cell::new(0);
        let lost = |_: &Path| {
            checks.set(checks.get() + 1);
            checks.get() == 1
        };
        assert!(execute_with(&plan, &target, &lost).is_err());
        assert!(target.join("file.bin").exists());
        assert!(!is_mount_point(&target));
        assert!(cfg!(windows) || is_mount_point(Path::new("/")));
        Ok(())
    }
}
