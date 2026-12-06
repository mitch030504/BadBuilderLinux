use crate::HelperResponse;
use anyhow::{Context, Result, bail, ensure};
use badbuilder_core::disks::{
    DiskIdentity, DiskInfo, FinalizeResult, HelperRequest, PreparedTarget, formatter,
    inventory::{self, LinuxInventory},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::Duration,
};
const LSBLK_ARGS: &[&str] = &[
    "--json",
    "--bytes",
    "--paths",
    "--output",
    "NAME,KNAME,PATH,PKNAME,TYPE,SIZE,MODEL,SERIAL,WWN,TRAN,RM,HOTPLUG,RO,FSTYPE,LABEL,MOUNTPOINTS",
];
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeaseRecord {
    device: String,
    fingerprint: String,
    uid: u32,
    gid: u32,
    token: String,
    mount_root: PathBuf,
}
impl LeaseRecord {
    fn matches(&self, r: &HelperRequest) -> bool {
        self.device == r.device
            && self.fingerprint == r.fingerprint
            && self.uid == r.uid
            && self.gid == r.gid
            && self.token == r.token
            && r.mount.as_ref() == Some(&self.mount_root)
    }
}
fn executable(name: &str) -> Result<PathBuf> {
    badbuilder_core::paths::find_executable(
        name,
        std::env::var_os("PATH").as_deref(),
        crate::effective_uid() == 0,
    )
}
/// A literal program for every command the original starts, so this module cannot start any
/// other program (and never the app itself, except through `sudo`).
fn literal(name: &str) -> Result<Command> {
    Ok(match name {
        "lsblk" => Command::new("lsblk"),
        "findmnt" => Command::new("findmnt"),
        "umount" => Command::new("umount"),
        "wipefs" => Command::new("wipefs"),
        "blockdev" => Command::new("blockdev"),
        "mount" => Command::new("mount"),
        "sync" => Command::new("sync"),
        "udevadm" => Command::new("udevadm"),
        "sudo" => Command::new("sudo"),
        other => bail!("Unexpected command '{other}'."),
    })
}
/// The original's `ProcessRunner`: find the command on PATH, then start exactly that file. The
/// literal name is resolved on PATH without empty entries, which finds the same file; a file
/// that cannot be executed fails to start, as in the original.
fn prepared(name: &str) -> Result<Command> {
    use std::os::unix::fs::PermissionsExt;
    let found = executable(name)?;
    ensure!(
        fs::metadata(&found).is_ok_and(|m| m.permissions().mode() & 0o111 != 0),
        "Required command '{name}' could not be started. Ensure it is installed and on PATH."
    );
    let path = std::env::var_os("PATH").unwrap_or_default();
    let cleaned =
        std::env::join_paths(std::env::split_paths(&path).filter(|p| !p.as_os_str().is_empty()))?;
    let mut command = literal(name)?;
    command.env("PATH", cleaned);
    Ok(command)
}
fn run(name: &str, args: &[&str]) -> Result<Output> {
    prepared(name)?
        .args(args)
        .stdin(Stdio::inherit())
        .output()
        .with_context(|| {
            format!("Required command '{name}' could not be started. Ensure it is installed and on PATH.")
        })
}
fn success(output: Output, description: &str) -> Result<Output> {
    ensure!(
        output.status.success(),
        "{description} failed with exit code {}: {}",
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output)
}
fn read_inventory(paths: &[PathBuf]) -> Result<LinuxInventory> {
    let lsblk = success(run("lsblk", LSBLK_ARGS)?, "Disk enumeration (lsblk)")?;
    let findmnt = success(
        run(
            "findmnt",
            &["--json", "--real", "--output", "SOURCE,TARGET"],
        )?,
        "Mounted-filesystem enumeration (findmnt)",
    )?;
    let swaps = if Path::new("/proc/swaps").exists() {
        fs::read_to_string("/proc/swaps")?
    } else {
        String::new()
    };
    inventory::parse(
        std::str::from_utf8(&lsblk.stdout)?,
        std::str::from_utf8(&findmnt.stdout)?,
        &swaps,
        &paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
    )
}
fn protected_paths() -> Result<Vec<PathBuf>> {
    Ok(vec![
        std::env::current_dir()?,
        badbuilder_core::paths::cache_root()?,
        std::env::current_exe()?
            .parent()
            .context("Executable has no directory")?
            .to_path_buf(),
    ])
}
pub(super) fn enumerate() -> Result<Vec<DiskInfo>> {
    Ok(read_inventory(&protected_paths()?)?.eligible_disks)
}
fn current_ids() -> (u32, u32) {
    // SAFETY: getuid/getgid are argument-free libc queries.
    unsafe { (libc::getuid(), libc::getgid()) }
}
fn invoke_helper(args: &[String]) -> Result<HelperResponse> {
    let output = prepared("sudo")?
        .arg("--")
        .arg(std::env::current_exe()?)
        .args(args)
        .stdin(Stdio::inherit())
        .output()?;
    let response: HelperResponse = serde_json::from_slice(&output.stdout).with_context(|| {
        format!(
            "The privileged disk helper returned invalid output ({}).",
            String::from_utf8_lossy(&output.stderr).trim()
        )
    })?;
    ensure!(
        output.status.success() || !response.success,
        "The privileged disk helper exited with code {:?}.",
        output.status.code()
    );
    Ok(response)
}
fn helper_arguments(
    operation: &str,
    identity: &DiskIdentity,
    token: &str,
    mount: Option<&Path>,
) -> Result<Vec<String>> {
    let (uid, gid) = current_ids();
    let mut args = vec![
        "--disk-helper".into(),
        operation.into(),
        "--device".into(),
        identity.device_path.clone(),
        "--fingerprint".into(),
        identity.fingerprint.clone(),
        "--uid".into(),
        uid.to_string(),
        "--gid".into(),
        gid.to_string(),
        "--token".into(),
        token.into(),
        "--workspace".into(),
        std::env::current_dir()?.to_string_lossy().into_owned(),
        "--cache".into(),
        badbuilder_core::paths::cache_root()?
            .to_string_lossy()
            .into_owned(),
    ];
    if let Some(mount) = mount {
        args.push("--mount".into());
        args.push(mount.to_string_lossy().into_owned());
    }
    Ok(args)
}
pub(super) fn prepare(selected: &DiskIdentity) -> Result<PreparedTarget> {
    crate::revalidate(selected)?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let response = invoke_helper(&helper_arguments("prepare", selected, &token, None)?)?;
    ensure!(
        response.success,
        "{}",
        response
            .error
            .as_deref()
            .unwrap_or("The privileged disk helper did not prepare the USB disk.")
    );
    let mount_root = response
        .mount_root
        .context("The privileged disk helper did not prepare the USB disk.")?;
    ensure!(
        !mount_root.as_os_str().is_empty(),
        "The privileged disk helper returned an empty mount directory."
    );
    Ok(PreparedTarget {
        mount_root,
        identity: selected.clone(),
        backend: "linux".into(),
        cleanup_token: token,
        requires_finalize: true,
    })
}
pub(super) fn finalize(target: &PreparedTarget) -> Result<FinalizeResult> {
    let result = (|| -> Result<HelperResponse> {
        invoke_helper(&helper_arguments(
            "finalize",
            &target.identity,
            &target.cleanup_token,
            Some(&target.mount_root),
        )?)
    })();
    Ok(match result {
        Ok(r) => FinalizeResult {
            success: r.success,
            still_mounted: r.still_mounted,
            error: r.error,
        },
        Err(e) => FinalizeResult {
            success: false,
            still_mounted: true,
            error: Some(e.to_string()),
        },
    })
}
fn expected_mount(uid: u32, token: &str) -> PathBuf {
    Path::new("/run/badbuilder")
        .join(uid.to_string())
        .join(token)
}
fn validate_context(request: &HelperRequest) -> Result<()> {
    ensure!(
        crate::effective_uid() == 0,
        "The disk helper must be invoked through sudo."
    );
    for (name, expected) in [("SUDO_UID", request.uid), ("SUDO_GID", request.gid)] {
        ensure!(
            badbuilder_core::disks::sudo_id_matches(std::env::var(name).ok().as_deref(), expected),
            "The disk helper caller does not match {name}."
        );
    }
    Ok(())
}
pub(super) fn execute_helper(request: &HelperRequest) -> Result<HelperResponse> {
    validate_context(request)?;
    if request.operation == "prepare" {
        helper_prepare(request)
    } else {
        helper_finalize(request)
    }
}
fn helper_inventory(r: &HelperRequest) -> Result<LinuxInventory> {
    read_inventory(&[
        r.workspace.clone(),
        r.cache.clone(),
        std::env::current_exe()?
            .parent()
            .context("Executable has no directory")?
            .to_path_buf(),
    ])
}
fn helper_revalidate(r: &HelperRequest) -> Result<DiskInfo> {
    let disk=helper_inventory(r)?.eligible_disks.into_iter().find(|d|d.device_path()==r.device).with_context(||format!("{} is not an eligible writable USB/removable disk or is a protected system device.",r.device))?;
    ensure!(
        disk.identity.fingerprint == r.fingerprint,
        "The hardware identity of {} changed. Nothing was written.",
        r.device
    );
    ensure!(!disk.is_read_only, "{} is read-only.", r.device);
    Ok(disk)
}
fn paths(r: &HelperRequest) -> (PathBuf, PathBuf) {
    let stem = format!("badbuilder-{}", r.fingerprint[..24].to_ascii_lowercase());
    (
        Path::new("/run/lock").join(format!("{stem}.lease.json")),
        Path::new("/run/lock").join(format!("{stem}.lock")),
    )
}
fn operation_lock(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    fs2::FileExt::try_lock_exclusive(&file)
        .context("Another BadBuilder operation is using this disk.")?;
    Ok(file)
}
fn unmount_children(r: &HelperRequest, disk: DiskInfo) -> Result<DiskInfo> {
    let mut mount_points = disk
        .volumes
        .into_iter()
        .flat_map(|v| v.mount_points)
        .collect::<Vec<_>>();
    mount_points.sort();
    mount_points.dedup();
    mount_points.sort_by_key(|s| std::cmp::Reverse(s.len()));
    for mount in mount_points {
        success(
            run("umount", &["--", &mount])?,
            &format!("Unmounting {mount}"),
        )?;
    }
    let current = helper_revalidate(r)?;
    ensure!(
        !current.volumes.iter().any(|v| !v.mount_points.is_empty()),
        "One or more volumes on {} remain mounted.",
        r.device
    );
    Ok(current)
}
fn wait_partition(r: &HelperRequest) -> Result<String> {
    for _ in 0..40 {
        let inv = helper_inventory(r)?;
        ensure!(
            inv.eligible_disks
                .iter()
                .any(|d| d.device_path() == r.device && d.identity.fingerprint == r.fingerprint),
            "The identity or safety status of {} changed after formatting.",
            r.device
        );
        if let Some(node) = inv
            .all_nodes
            .iter()
            .find(|n| n.kind == "disk" && n.path == r.device)
        {
            let parts = node
                .children
                .iter()
                .map(|i| &inv.all_nodes[*i])
                .filter(|n| n.kind == "part")
                .collect::<Vec<_>>();
            ensure!(
                parts.len() <= 1,
                "Unexpected partition layout appeared on {}.",
                r.device
            );
            if let Some(part) = parts.first() {
                return Ok(part.path.clone());
            }
        }
        thread::sleep(Duration::from_millis(250));
    }
    bail!("The new partition on {} did not appear.", r.device)
}
fn real_directory(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "Refusing unsafe runtime path: {}",
        path.display()
    );
    Ok(())
}
fn owner(path: &Path, uid: u32, gid: u32) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: CString is NUL terminated; UID/GID are validated request values.
    let changed = unsafe { libc::chown(path.as_ptr(), uid, gid) } == 0;
    ensure!(
        changed,
        "Could not assign ownership of {}: {}",
        path.to_string_lossy(),
        std::io::Error::last_os_error()
    );
    Ok(())
}
fn create_mount(path: &Path, uid: u32, gid: u32) -> Result<()> {
    let root = Path::new("/run/badbuilder");
    fs::create_dir_all(root)?;
    real_directory(root)?;
    owner(root, 0, 0)?;
    fs::set_permissions(root, fs::Permissions::from_mode(0o755))?;
    let uid_root = root.join(uid.to_string());
    fs::create_dir_all(&uid_root)?;
    real_directory(&uid_root)?;
    owner(&uid_root, 0, 0)?;
    fs::set_permissions(&uid_root, fs::Permissions::from_mode(0o711))?;
    fs::create_dir(path)
        .context("The randomized USB mount directory already exists or could not be created.")?;
    real_directory(path)?;
    owner(path, uid, gid)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}
fn delete_mount(path: &Path, uid: u32) -> Result<()> {
    if path.exists() {
        fs::remove_dir(path)?;
    }
    for directory in [
        Path::new("/run/badbuilder").join(uid.to_string()),
        PathBuf::from("/run/badbuilder"),
    ] {
        if directory.is_dir() && fs::read_dir(&directory)?.next().is_none() {
            fs::remove_dir(directory)?;
        }
    }
    Ok(())
}
fn verify_mount(partition: &str, mount: &Path, uid: u32, gid: u32) -> Result<()> {
    let output = success(
        run(
            "findmnt",
            &[
                "--json",
                "--mountpoint",
                &mount.to_string_lossy(),
                "--output",
                "SOURCE,TARGET,OPTIONS",
            ],
        )?,
        "Verifying prepared USB mount",
    )?;
    let v: Value = serde_json::from_slice(&output.stdout)?;
    let mounts = v
        .get("filesystems")
        .and_then(Value::as_array)
        .context("findmnt did not report a filesystem.")?;
    ensure!(
        mounts.len() == 1,
        "The prepared USB mount did not identify one filesystem."
    );
    let fs = &mounts[0];
    let options: HashSet<&str> = fs
        .get("options")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split(',')
        .collect();
    let target = badbuilder_core::paths::full_path(Path::new(
        fs.get("target").and_then(Value::as_str).unwrap_or_default(),
    ))?;
    let private = options.contains("umask=0077")
        || (options.contains("fmask=0077") && options.contains("dmask=0077"));
    ensure!(
        fs.get("source").and_then(Value::as_str) == Some(partition)
            && target == mount
            && ["nodev", "nosuid", "noexec"]
                .iter()
                .all(|s| options.contains(s))
            && options.contains(format!("uid={uid}").as_str())
            && options.contains(format!("gid={gid}").as_str())
            && private,
        "The prepared USB mount did not have the expected source, ownership, and safety options."
    );
    Ok(())
}
fn helper_prepare(r: &HelperRequest) -> Result<HelperResponse> {
    for name in ["lsblk", "findmnt", "umount", "wipefs", "blockdev", "mount"] {
        executable(name)?;
    }
    let disk = helper_revalidate(r)?;
    let (lease_path, lock_path) = paths(r);
    let _lock = operation_lock(&lock_path)?;
    ensure!(
        !lease_path.exists(),
        "Another BadBuilder operation already owns {}. Finalize it before retrying.",
        r.device
    );
    let lease = LeaseRecord {
        device: r.device.clone(),
        fingerprint: r.fingerprint.clone(),
        uid: r.uid,
        gid: r.gid,
        token: r.token.clone(),
        mount_root: expected_mount(r.uid, &r.token),
    };
    {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&lease_path)?;
        serde_json::to_writer(&mut file, &lease)?;
        file.flush()?;
        file.sync_all()?;
    }
    let mut mounted = false;
    let result = (|| -> Result<HelperResponse> {
        let disk = unmount_children(r, disk)?;
        success(
            run("wipefs", &["--all", "--", &r.device])?,
            &format!("Wiping old filesystem signatures on {}", r.device),
        )?;
        {
            let mut file = OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_SYNC)
                .open(&r.device)?;
            // The original opens the device with FileShare.None, an exclusive BSD lock on Linux;
            // systemd-udevd leaves a locked disk alone. The lock is held until the kernel has
            // re-read the new table, so udevd cannot re-probe the disk while blockdev asks for it
            // (https://systemd.io/BLOCK_DEVICE_LOCKING/).
            fs2::FileExt::try_lock_exclusive(&file)
                .with_context(|| format!("{} is in use by another process.", r.device))?;
            formatter::format_fat32(&mut file, disk.size())?;
            file.sync_all()?;
            success(
                run("blockdev", &["--rereadpt", &r.device])?,
                "Refreshing the partition table",
            )?;
        }
        if let Err(error) = run("udevadm", &["settle", "--timeout=10"]) {
            eprintln!("udevadm is unavailable; polling for the new partition instead: {error}");
        }
        let partition = wait_partition(r)?;
        unmount_children(r, helper_revalidate(r)?)?;
        create_mount(&lease.mount_root, r.uid, r.gid)?;
        let options = format!("nodev,nosuid,noexec,uid={},gid={},umask=0077", r.uid, r.gid);
        let mount_path = lease.mount_root.to_string_lossy();
        let mut output = run(
            "mount",
            &["--options", &options, "--", &partition, &mount_path],
        )?;
        if !output.status.success() {
            let current = helper_revalidate(r)?;
            if current.volumes.iter().any(|v| !v.mount_points.is_empty()) {
                unmount_children(r, current)?;
                output = run(
                    "mount",
                    &["--options", &options, "--", &partition, &mount_path],
                )?;
            }
        }
        success(output, &format!("Mounting {partition}"))?;
        mounted = true;
        verify_mount(&partition, &lease.mount_root, r.uid, r.gid)?;
        Ok(HelperResponse::success(Some(lease.mount_root.clone())))
    })();
    match result {
        Ok(response) => Ok(response),
        Err(error) => {
            if mounted {
                mounted = run("umount", &["--", &lease.mount_root.to_string_lossy()])
                    .map_or(true, |o| !o.status.success());
            }
            if !mounted {
                delete_mount(&lease.mount_root, r.uid)?;
                fs::remove_file(lease_path)?;
                Err(error)
            } else {
                bail!(
                    "USB preparation failed, and the target remains mounted at {}: {error}",
                    lease.mount_root.display()
                )
            }
        }
    }
}
fn helper_finalize(r: &HelperRequest) -> Result<HelperResponse> {
    for name in ["findmnt", "umount", "sync"] {
        executable(name)?;
    }
    let (lease_path, lock_path) = paths(r);
    let _lock = operation_lock(&lock_path)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&lease_path)
        .context("No active disk lease exists for this finalize request.")?;
    let lease: LeaseRecord =
        serde_json::from_reader(file).context("The active disk lease is corrupt.")?;
    ensure!(
        lease.matches(r),
        "The finalize request does not match the active disk lease."
    );
    helper_revalidate(r)?;
    let mount = lease.mount_root.to_string_lossy();
    if run("findmnt", &["--mountpoint", &mount])?.status.success() {
        if !run("sync", &["--file-system", &mount])?.status.success() {
            return Ok(HelperResponse {
                success: false,
                mount_root: Some(lease.mount_root),
                still_mounted: true,
                error: Some("Could not flush all USB writes before unmounting.".into()),
            });
        }
        let output = run("umount", &["--", &mount])?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Ok(HelperResponse {
                success: false,
                mount_root: Some(lease.mount_root),
                still_mounted: true,
                error: Some(if stderr.trim().is_empty() {
                    "The USB remains mounted because normal unmounting failed. Close programs using it and retry.".into()
                } else {
                    format!("The USB remains mounted: {}", stderr.trim())
                }),
            });
        }
    }
    delete_mount(&lease.mount_root, r.uid)?;
    fs::remove_file(lease_path)?;
    Ok(HelperResponse::success(None))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn request() -> Vec<String> {
        [
            "prepare",
            "--device",
            "/dev/sdb",
            "--fingerprint",
            &"A".repeat(64),
            "--uid",
            "1000",
            "--gid",
            "1000",
            "--token",
            &"b".repeat(32),
            "--workspace",
            "/work",
            "--cache",
            "/cache",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    }
    #[test]
    fn parser_rejects_unknown_duplicate_and_incomplete_arguments() {
        assert!(badbuilder_core::disks::parse_helper_request(&["wipe".into()]).is_err());
        let mut args = request();
        args.extend(["--force".into(), "true".into()]);
        assert!(badbuilder_core::disks::parse_helper_request(&args).is_err());
        let mut args = request();
        args.extend(["--uid".into(), "1000".into()]);
        assert!(badbuilder_core::disks::parse_helper_request(&args).is_err());
        let mut args = request();
        args.push("--mount".into());
        assert!(badbuilder_core::disks::parse_helper_request(&args).is_err());
    }
    #[test]
    fn parser_enforces_caller_token_and_exact_mount() -> Result<()> {
        let r = badbuilder_core::disks::parse_helper_request(&request())?;
        assert_eq!(r.uid, 1000);
        let mut args = request();
        args[0] = "finalize".into();
        args.extend(["--mount".into(), "/run/badbuilder/1000/other".into()]);
        assert!(badbuilder_core::disks::parse_helper_request(&args).is_err());
        let last = args.len() - 1;
        args[last] = format!("/run/badbuilder/1000/{}", "b".repeat(32));
        assert!(badbuilder_core::disks::parse_helper_request(&args).is_ok());
        Ok(())
    }
    #[test]
    fn argument_construction_preserves_hostile_device_as_one_argument() -> Result<()> {
        let id = DiskIdentity::create(
            "/dev/sdb; touch /tmp/not-run",
            Some("USB"),
            Some("SERIAL"),
            None,
            2_000_000_000,
            Some("usb"),
            None,
        )?;
        let args = helper_arguments("prepare", &id, &"b".repeat(32), None)?;
        assert_eq!(args[2], "--device");
        assert_eq!(args[3], id.device_path);
        assert_eq!(["--rereadpt", id.device_path.as_str()].len(), 2);
        Ok(())
    }
}
