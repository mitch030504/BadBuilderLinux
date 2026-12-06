//! Complete copy planning before any destructive disk operation.
use crate::archive::validate_layout;
use crate::models::{Artifact, Operation, OperationKind};
use crate::paths::{normalize_relative_path, resolve_inside, validate_fat_relative_path};
use crate::runtime::check_cancelled;
use anyhow::{Context, Result, bail, ensure};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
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
fn source_path(staging: &Path, operation: &Operation) -> Result<PathBuf> {
    ensure!(
        !staging.as_os_str().is_empty(),
        "{:?} requires a staging root.",
        operation.kind
    );
    let relative = operation
        .source
        .as_deref()
        .context("An installation operation requires a source path.")?;
    let relative = normalize_relative_path(relative)?;
    let mut current = std::path::absolute(staging)?;
    for component in relative.split('/').filter(|v| *v != ".") {
        if component.eq_ignore_ascii_case("<SUBFOLDER>") {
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
        } else {
            current.push(component);
        }
    }
    let root = std::path::absolute(staging)?;
    ensure!(
        current.starts_with(&root),
        "A staged source escapes its root: {relative}"
    );
    Ok(current)
}
fn add_destination(
    destinations: &mut HashMap<String, u64>,
    path: &str,
    size: u64,
    allow: bool,
) -> Result<bool> {
    let key = folded(path);
    let collided = destinations.contains_key(&key);
    ensure!(
        allow || !collided,
        "Multiple artifacts would write the same FAT path: {path}"
    );
    destinations.insert(key, size);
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
fn plan_operation(
    operation: &Operation,
    staging: &Path,
    actions: &mut Vec<PlannedAction>,
    destinations: &mut HashMap<String, u64>,
    allow_overwrite: bool,
) -> Result<()> {
    let destination = target_path(&operation.destination)?;
    let allowed: HashSet<_> = operation
        .allowed_overwrite
        .iter()
        .map(|p| target_path(p).map(|p| folded(&p)))
        .collect::<Result<_>>()?;
    let mut matched = HashSet::new();
    let mut add = |path: &str, size: u64| -> Result<()> {
        let key = folded(path);
        let explicit = allowed.contains(&key);
        if add_destination(destinations, path, size, allow_overwrite || explicit)? && explicit {
            matched.insert(key);
        }
        Ok(())
    };
    match operation.kind {
        OperationKind::CopyDirectory => {
            let source = source_path(staging, operation)?;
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
            // Walk without following symlinks: extracted staging never contains links.
            let mut directories = Vec::new();
            let mut files = Vec::new();
            for entry in walkdir::WalkDir::new(&source).min_depth(1) {
                check_cancelled()?;
                let entry = entry?;
                ensure!(
                    !entry.file_type().is_symlink(),
                    "A staged source contains a link: {}",
                    entry.path().display()
                );
                if entry.file_type().is_dir() {
                    directories.push(entry.into_path());
                } else if entry.file_type().is_file() {
                    files.push(entry.into_path());
                } else {
                    bail!(
                        "A staged source is not a regular file: {}",
                        entry.path().display()
                    );
                }
            }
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
                add(&target, size)?;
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
            let source = source_path(staging, operation)?;
            ensure!(
                source.is_file(),
                "Staged file not found: {}",
                source.display()
            );
            let size = fs::metadata(&source)?.len();
            add(&destination, size)?;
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
            add(&destination, size)?;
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
            // Drop the closure borrow before modifying the map directly.
            let size = destinations.remove(&folded(&source)).with_context(|| {
                format!("A rename source is not produced by the preflight plan: {source}")
            })?;
            let key = folded(&destination);
            let explicit = allowed.contains(&key);
            if add_destination(
                destinations,
                &destination,
                size,
                allow_overwrite || explicit,
            )? && explicit
            {
                matched.insert(key);
            }
            actions.push(action(
                ActionKind::MoveFile,
                destination,
                Some(PathBuf::from(source)),
                vec![],
                size,
            ));
        }
    }
    let mut unmatched: Vec<_> = allowed.difference(&matched).cloned().collect();
    unmatched.sort();
    ensure!(
        unmatched.is_empty(),
        "The expected installation overwrite did not occur: {}",
        unmatched.join(", ")
    );
    Ok(())
}
fn validate_shape(actions: &[PlannedAction]) -> Result<()> {
    let directories: HashSet<_> = actions
        .iter()
        .filter(|a| a.kind == ActionKind::CreateDirectory)
        .map(|a| folded(&a.destination))
        .collect();
    let files: HashSet<_> = actions
        .iter()
        .filter(|a| a.kind != ActionKind::CreateDirectory)
        .map(|a| folded(&a.destination))
        .collect();
    for file in &files {
        ensure!(
            !directories.contains(file),
            "The installation plan treats the same FAT path as both a file and directory: {file}"
        );
        ensure!(
            !files.iter().any(|other| other != file
                && other.starts_with(&format!("{}/", file.trim_end_matches('/')))),
            "The installation plan places another file beneath file path: {file}"
        );
    }
    Ok(())
}
pub fn build_plan(
    artifacts: &[(Artifact, PathBuf)],
    extra: &[Operation],
    capacity: u64,
) -> Result<InstallPlan> {
    let mut actions = Vec::new();
    let mut destinations = HashMap::new();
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
    validate_shape(&actions)?;
    let required = destinations.values().try_fold(0u64, |sum, n| {
        sum.checked_add(*n).context("Installation size overflow.")
    })?;
    let required = required
        .checked_add((16 * 1024 * 1024).max(required / 20))
        .context("Installation size overflow.")?;
    ensure!(
        required <= capacity,
        "The selected artifacts require at least {required} bytes, but the target disk has {capacity} bytes."
    );
    Ok(InstallPlan {
        actions,
        required_bytes: required,
    })
}
pub fn execute(plan: &InstallPlan, target: &Path) -> Result<()> {
    ensure!(
        target.is_dir(),
        "The prepared target mount does not exist: {}",
        target.display()
    );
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
                let mut input = File::open(source)?;
                ensure!(
                    input.metadata()?.len() == action.size,
                    "A staged source changed after preflight: {}",
                    source.display()
                );
                fs::create_dir_all(destination.parent().context("Destination has no parent.")?)?;
                let mut output = File::create(destination)?;
                let mut buffer = [0; 81920];
                loop {
                    check_cancelled()?;
                    let read = input.read(&mut buffer)?;
                    if read == 0 {
                        break;
                    }
                    output.write_all(&buffer[..read])?;
                }
            }
            ActionKind::WriteFile => {
                fs::create_dir_all(destination.parent().context("Destination has no parent.")?)?;
                fs::write(destination, &action.contents)?;
            }
            ActionKind::MoveFile => {
                let relative = action
                    .source
                    .as_ref()
                    .context("A planned move has no source.")?
                    .to_string_lossy();
                let source = resolve_inside(target, &relative)?;
                ensure!(
                    source.is_file(),
                    "Staged file not found: {}",
                    source.display()
                );
                fs::create_dir_all(destination.parent().context("Destination has no parent.")?)?;
                fs::rename(source, destination)?;
            }
        }
    }
    Ok(())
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
        execute(&plan, &target)?;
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
        assert!(execute(&plan, &target).is_err());
        assert!(!target.join("file.bin").exists());
        Ok(())
    }
}
