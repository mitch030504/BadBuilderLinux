//! `LinuxDiskBackend`, `LinuxDiskHelper`, `LinuxProtectedPaths`, `LinuxStableId`,
//! `ExclusiveDeviceHandle` and the Linux half of `ProcessRunner`.
use crate::HelperResponse;
use anyhow::{Context, Result, anyhow, bail, ensure};
use badbuilder_core::{
    disks::{
        DiskIdentity, DiskInfo, FinalizeResult, HelperRequest, PreparedTarget, formatter,
        inventory::{self, LinuxInventory},
    },
    paths, runtime,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashSet,
    ffi::{CStr, OsStr, OsString},
    fmt,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    mem::MaybeUninit,
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        io::AsRawFd,
        process::ExitStatusExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// C# v2.5.0 also asks for `MD_UUID`, a column no util-linux lsblk has, so its enumeration fails
/// with "unknown column" (ADR-013). A RAID member's `UUID` already carries the array UUID.
const LSBLK_ARGS: &[&str] = &[
    "--json",
    "--bytes",
    "--paths",
    "--output",
    "NAME,KNAME,PATH,PKNAME,TYPE,SIZE,MODEL,SERIAL,WWN,TRAN,RM,HOTPLUG,RO,FSTYPE,LABEL,UUID,MOUNTPOINTS",
];
const FINDMNT_ARGS: &[&str] = &["--json", "--real", "--output", "SOURCE,TARGET"];
/// Any disk backing a mount at (or above) one of these paths is never offered as a target.
const SYSTEM_ROOTS: [&str; 17] = [
    "/",
    "/boot",
    "/boot/efi",
    "/efi",
    "/home",
    "/root",
    "/srv",
    "/var",
    "/usr",
    "/opt",
    "/etc",
    "/tmp",
    "/run",
    "/snap",
    "/nix",
    "/lib",
    "/lib64",
];
/// Variables a caller could use to inject code into commands started as root.
const LOADER_VARIABLES: [&str; 4] = ["LD_PRELOAD", "LD_LIBRARY_PATH", "LD_AUDIT", "LD_DEBUG"];
const RUNTIME_ROOT: &str = "/run/badbuilder";
const BY_ID_ROOT: &str = "/dev/disk/by-id";
const BLKGETSIZE64: u64 = 0x8008_1272;
const BLKRRPART: u64 = 0x125f;

// ---------------------------------------------------------------------------------------------
// ProcessRunner
// ---------------------------------------------------------------------------------------------

/// `TimeoutException` from `ProcessRunner.RunAsync`. Unlike a failed or missing command it is not
/// an I/O failure, so finalization reports it instead of folding it into a cleanup result.
#[derive(Debug)]
pub(crate) struct CommandTimeout(String);
impl fmt::Display for CommandTimeout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for CommandTimeout {}

struct ProcessResult {
    exit_code: i32,
    stdout: String,
    stderr: String,
}
impl ProcessResult {
    fn ensure_success(&self, description: &str) -> Result<()> {
        if self.exit_code != 0 {
            let stderr = self.stderr.trim();
            let details = if stderr.is_empty() {
                "No diagnostic output was returned."
            } else {
                stderr
            };
            bail!(
                "{description} failed with exit code {}: {details}",
                self.exit_code
            );
        }
        Ok(())
    }
}

fn is_root() -> bool {
    crate::effective_uid() == 0
}
/// `ProcessRunner.RequireExecutable`.
fn require_executable(name: &str) -> Result<PathBuf> {
    paths::find_executable(name, std::env::var_os("PATH").as_deref(), is_root())
}
/// The directories `require_executable` searched. The command is started by its literal name with
/// exactly these on `PATH`, so the file that was validated is the file that runs.
fn search_path(system_only: bool) -> Result<OsString> {
    if system_only || is_root() {
        return Ok(paths::SYSTEM_SEARCH_PATH.join(":").into());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    Ok(std::env::join_paths(
        std::env::split_paths(&path).filter(|entry| entry.is_absolute()),
    )?)
}
/// A literal program for every command the original starts, so this module cannot start any
/// other program (and never the app itself, except through `sudo`).
fn literal(name: &str) -> Result<Command> {
    Ok(match name {
        "lsblk" => Command::new("lsblk"),
        "findmnt" => Command::new("findmnt"),
        "umount" => Command::new("umount"),
        "mount" => Command::new("mount"),
        "sync" => Command::new("sync"),
        "udevadm" => Command::new("udevadm"),
        "sudo" => Command::new("sudo"),
        other => bail!("Unexpected command '{other}'."),
    })
}
/// `TimeSpan.ToString()` for a whole number of seconds.
fn time_span(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}
fn collect(pipe: Option<impl Read + Send + 'static>) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}
fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}
/// `ProcessRunner.RunAsync`: output captured, the caller's environment kept except as root, where
/// `PATH` is the system search path and the loader variables are removed. A command that runs
/// longer than five minutes is killed.
fn execute<S: AsRef<OsStr>>(
    name: &str,
    file: &Path,
    system_only: bool,
    args: &[S],
    input: Option<&str>,
) -> Result<ProcessResult> {
    let mut command = literal(name)?;
    command
        .args(args)
        .env("PATH", search_path(system_only)?)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::inherit()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if is_root() {
        for variable in LOADER_VARIABLES {
            command.env_remove(variable);
        }
    }
    let mut child = command.spawn().with_context(|| {
        format!(
            "Required command '{}' could not be started. Ensure it is installed and on PATH.",
            file.display()
        )
    })?;
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    let stdout = collect(child.stdout.take());
    let stderr = collect(child.stderr.take());
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        let written = stdin
            .write_all(input.as_bytes())
            .and_then(|()| stdin.flush());
        drop(stdin);
        if let Err(error) = written {
            stop(&mut child);
            return Err(error.into());
        }
    }
    let mut pause = Duration::from_millis(1);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if runtime::is_cancelled() {
            stop(&mut child);
            runtime::check_cancelled()?;
        }
        if Instant::now() >= deadline {
            stop(&mut child);
            return Err(CommandTimeout(format!(
                "Command '{}' did not finish within {}.",
                file.display(),
                time_span(COMMAND_TIMEOUT)
            ))
            .into());
        }
        thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(20));
    };
    let exit_code = status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0));
    let output = |handle: thread::JoinHandle<String>| {
        handle
            .join()
            .map_err(|_| anyhow!("Reading the output of '{}' failed.", file.display()))
    };
    Ok(ProcessResult {
        exit_code,
        stdout: output(stdout)?,
        stderr: output(stderr)?,
    })
}
fn run(name: &str, args: &[&str]) -> Result<ProcessResult> {
    let file = require_executable(name)?;
    execute(name, &file, false, args, None)
}
fn ensure_commands(names: &[&str]) -> Result<()> {
    for name in names {
        require_executable(name)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Protected paths, user homes and stable ids
// ---------------------------------------------------------------------------------------------

/// `AppContext.BaseDirectory`: the folder holding the running executable.
fn base_directory() -> Result<PathBuf> {
    Ok(std::env::current_exe()?
        .parent()
        .context("Executable has no directory")?
        .to_path_buf())
}
fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
/// `AppPaths.HomeRoot`: the user profile folder, or the root when it is unknown or missing.
fn home_root() -> String {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .or_else(std::env::home_dir)
        .filter(|home| home.is_dir());
    home.and_then(|home| paths::full_path(&home).ok())
        .map_or_else(|| "/".to_owned(), |home| text(&home))
}
/// `LinuxProtectedPaths.AllHomeDirectories`.
fn all_home_directories() -> Vec<String> {
    let passwd = Path::new("/etc/passwd");
    if !passwd.exists() {
        return vec![];
    }
    fs::read_to_string(passwd)
        .map(|text| paths::passwd_homes(&text))
        .unwrap_or_default()
}
/// `LinuxNative.TryGetHomeDirectory`: the account database entry for `uid`.
fn native_home(uid: u32) -> Option<String> {
    let mut size = 4096usize;
    while size <= 1 << 20 {
        let mut buffer = vec![0 as libc::c_char; size];
        let mut entry = MaybeUninit::<libc::passwd>::uninit();
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: every pointer refers to live, writable storage of the stated size, and
        // getpwuid_r writes only inside it.
        let status = unsafe {
            libc::getpwuid_r(
                uid,
                entry.as_mut_ptr(),
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut result,
            )
        };
        if status == libc::ERANGE {
            size *= 2;
            continue;
        }
        if status != 0 || result.is_null() {
            return None;
        }
        // SAFETY: on success result points at the initialized entry.
        let directory = unsafe { (*result).pw_dir };
        if directory.is_null() {
            return None;
        }
        // SAFETY: pw_dir is a NUL-terminated string inside buffer, which is still alive.
        let directory = unsafe { CStr::from_ptr(directory) };
        return Some(directory.to_string_lossy().into_owned());
    }
    None
}
/// `LinuxUserHome.Resolve`: the caller's home folder, which the helper must protect.
fn user_home(uid: u32) -> Result<String> {
    let home = native_home(uid)
        .filter(|home| !home.trim().is_empty())
        .or_else(|| {
            let passwd = Path::new("/etc/passwd");
            if !passwd.exists() {
                return None;
            }
            fs::read_to_string(passwd)
                .ok()
                .and_then(|text| paths::passwd_home(&text, uid))
        });
    match home {
        Some(home) if !home.trim().is_empty() && Path::new(&home).is_absolute() => {
            Ok(text(&paths::full_path(Path::new(&home))?))
        }
        _ => bail!("The home directory for UID {uid} could not be resolved."),
    }
}
/// `LinuxProtectedPaths.ForApplication`. The inventory resolves each one to its real path.
fn application_protected_paths() -> Result<Vec<String>> {
    let mut protected = vec![
        text(&paths::full_path(&std::env::current_dir()?)?),
        text(&paths::cache_root()?),
        text(&base_directory()?),
        home_root(),
    ];
    protected.extend(SYSTEM_ROOTS.map(str::to_owned));
    protected.extend(all_home_directories());
    Ok(protected)
}
/// `LinuxProtectedPaths.ForHelper`.
fn helper_protected_paths(r: &HelperRequest) -> Result<Vec<String>> {
    let mut protected = vec![
        text(&r.workspace),
        text(&r.cache),
        text(&base_directory()?),
        user_home(r.uid)?,
    ];
    protected.extend(SYSTEM_ROOTS.map(str::to_owned));
    protected.extend(all_home_directories());
    Ok(protected)
}
/// `LinuxStableId.TryGet`: the first /dev/disk/by-id name linking to the device. It encodes the
/// serial, or the port for a device without one, so it survives renumbering of /dev nodes.
fn stable_id(device: &str) -> Option<String> {
    let root = Path::new(BY_ID_ROOT);
    if !root.is_dir() {
        return None;
    }
    let name = Path::new(device).file_name()?;
    let mut names: Vec<String> = fs::read_dir(root)
        .ok()?
        .filter_map(|entry| entry.ok())
        .filter(|entry| !entry.path().is_dir())
        .filter_map(|entry| {
            let target = fs::read_link(entry.path()).ok()?;
            (target.file_name() == Some(name))
                .then(|| entry.file_name().to_string_lossy().into_owned())
        })
        .collect();
    names.sort();
    names.into_iter().next()
}

// ---------------------------------------------------------------------------------------------
// LinuxDiskBackend (the application side)
// ---------------------------------------------------------------------------------------------

/// `LinuxDiskEnumerator.ReadAsync`: lsblk and findmnt run side by side.
fn read_inventory(protected: &[String]) -> Result<LinuxInventory> {
    let lsblk_file = require_executable("lsblk")?;
    let findmnt_file = require_executable("findmnt")?;
    let (lsblk, findmnt) = thread::scope(|scope| {
        let lsblk = scope.spawn(|| execute("lsblk", &lsblk_file, false, LSBLK_ARGS, None));
        let findmnt = execute("findmnt", &findmnt_file, false, FINDMNT_ARGS, None);
        let lsblk = lsblk
            .join()
            .unwrap_or_else(|_| Err(anyhow!("Disk enumeration (lsblk) failed.")));
        (lsblk, findmnt)
    });
    let (lsblk, findmnt) = (lsblk?, findmnt?);
    lsblk.ensure_success("Disk enumeration (lsblk)")?;
    findmnt.ensure_success("Mounted-filesystem enumeration (findmnt)")?;
    let swaps = if Path::new("/proc/swaps").exists() {
        fs::read_to_string("/proc/swaps")?
    } else {
        String::new()
    };
    inventory::parse(
        &lsblk.stdout,
        &findmnt.stdout,
        &swaps,
        protected,
        &stable_id,
    )
}
pub(super) fn enumerate() -> Result<Vec<DiskInfo>> {
    Ok(read_inventory(&application_protected_paths()?)?.eligible_disks)
}
fn current_ids() -> (u32, u32) {
    // SAFETY: getuid/getgid are argument-free libc queries.
    unsafe { (libc::getuid(), libc::getgid()) }
}
/// `LinuxDiskBackend.InvokeHelperAsync`: sudo from a system directory runs this executable, and
/// the cleanup token goes on standard input, never on a command line other users can read.
fn invoke_helper(args: &[String], token: &str) -> Result<HelperResponse> {
    let sudo = paths::find_system_executable("sudo")?;
    let executable =
        std::env::current_exe().context("The current executable path is unavailable.")?;
    let mut arguments: Vec<OsString> = vec!["--".into(), executable.into_os_string()];
    arguments.extend(args.iter().map(OsString::from));
    let process = execute("sudo", &sudo, true, &arguments, Some(&format!("{token}\n")))?;
    let response: Option<HelperResponse> =
        serde_json::from_str(process.stdout.trim()).map_err(|_| {
            let stderr = process.stderr.trim();
            let diagnostic = if stderr.is_empty() {
                "no diagnostics"
            } else {
                stderr
            };
            anyhow!("The privileged disk helper returned invalid output ({diagnostic}).")
        })?;
    let response = response.context("The privileged disk helper returned no result.")?;
    ensure!(
        process.exit_code == 0 || !response.success,
        "The privileged disk helper exited with code {}.",
        process.exit_code
    );
    Ok(response)
}
fn helper_arguments(
    operation: &str,
    identity: &DiskIdentity,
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
    ];
    if let Some(mount) = mount {
        args.push("--mount".into());
        args.push(text(mount));
    }
    args.extend([
        "--workspace".into(),
        text(&paths::full_path(&std::env::current_dir()?)?),
        "--cache".into(),
        text(&paths::cache_root()?),
    ]);
    Ok(args)
}
pub(super) fn prepare(selected: &DiskIdentity) -> Result<PreparedTarget> {
    crate::revalidate(selected)?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let response = invoke_helper(&helper_arguments("prepare", selected, None)?, &token)?;
    let mount_root = response
        .mount_root
        .filter(|root| response.success && !root.to_string_lossy().trim().is_empty());
    let Some(mount_root) = mount_root else {
        bail!(
            "{}",
            response
                .error
                .as_deref()
                .unwrap_or("The privileged disk helper did not prepare the USB disk.")
        )
    };
    Ok(PreparedTarget {
        mount_root,
        identity: selected.clone(),
        backend: "linux".into(),
        cleanup_token: token,
        requires_finalize: true,
    })
}
pub(super) fn finalize(target: &PreparedTarget) -> Result<FinalizeResult> {
    let response = helper_arguments("finalize", &target.identity, Some(&target.mount_root))
        .and_then(|args| invoke_helper(&args, &target.cleanup_token));
    match response {
        Ok(r) => Ok(FinalizeResult {
            success: r.success,
            still_mounted: r.still_mounted,
            error: r.error,
        }),
        Err(error) if error.is::<CommandTimeout>() || runtime::is_cancelled() => Err(error),
        Err(error) => Ok(FinalizeResult {
            success: false,
            still_mounted: true,
            error: Some(error.to_string()),
        }),
    }
}

// ---------------------------------------------------------------------------------------------
// ExclusiveDeviceHandle
// ---------------------------------------------------------------------------------------------

fn os_error() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}
/// The target held open with `O_EXCL`, so nothing can mount or open it exclusively while it is
/// erased, with the size check bound to this handle rather than to the path.
struct ExclusiveDevice {
    file: File,
}
impl ExclusiveDevice {
    fn open(path: &str, expected_size: u64) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_EXCL)
            .open(path)
            .map_err(|error| match error.raw_os_error() {
                Some(libc::EBUSY) => {
                    anyhow!("{path} is busy. Unmount every volume on it before retrying.")
                }
                Some(code) => anyhow!("Could not open {path} exclusively. OS error {code}."),
                None => error.into(),
            })?;
        let mut size = 0u64;
        // SAFETY: BLKGETSIZE64 writes one u64 through the pointer, which outlives the call.
        let status = unsafe { libc::ioctl(file.as_raw_fd(), BLKGETSIZE64 as _, &mut size) };
        ensure!(
            status == 0,
            "Could not read the device size. OS error {}.",
            os_error()
        );
        ensure!(
            size == expected_size,
            "The size of {path} changed after it was selected. Select the disk again."
        );
        Ok(Self { file })
    }
    fn reread_partition_table(&self) -> Result<()> {
        // SAFETY: BLKRRPART takes no argument and only acts on the open descriptor.
        let status = unsafe { libc::ioctl(self.file.as_raw_fd(), BLKRRPART as _) };
        ensure!(
            status == 0,
            "Could not re-read the partition table. OS error {}.",
            os_error()
        );
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// LinuxDiskHelper (runs as root through sudo)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeaseRecord {
    device: String,
    fingerprint: String,
    uid: u32,
    gid: u32,
    token: String,
    mount_root: PathBuf,
    #[serde(default)]
    pid: i64,
    #[serde(default)]
    boot_id: Option<String>,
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
fn expected_mount(uid: u32, token: &str) -> PathBuf {
    Path::new(RUNTIME_ROOT).join(uid.to_string()).join(token)
}
/// Whether the caller can modify a file with this owner, group and mode.
fn caller_can_write(owner: u32, group: u32, mode: u32, uid: u32, gid: u32) -> bool {
    (owner == uid && mode & 0o200 != 0) || (group == gid && mode & 0o020 != 0) || mode & 0o002 != 0
}
/// A helper the caller can replace would let sudo run the caller's code as root.
fn ensure_not_caller_writable(r: &HelperRequest) -> Result<()> {
    let executable = std::env::current_exe()
        .ok()
        .filter(|path| !path.as_os_str().is_empty())
        .context("The disk helper executable path is unavailable.")?;
    let executable = paths::full_path(&executable)?;
    let mut candidates = vec![text(&executable)];
    if let Some(directory) = executable.parent() {
        let directory = text(directory);
        candidates.push(format!("{}/", directory.trim_end_matches('/')));
        candidates.push(directory);
    }
    let mut seen = HashSet::new();
    for path in candidates
        .into_iter()
        .filter(|path| seen.insert(path.clone()))
    {
        let metadata =
            fs::metadata(&path).map_err(|_| anyhow!("Could not verify ownership of {path}."))?;
        ensure!(
            !caller_can_write(
                metadata.uid(),
                metadata.gid(),
                metadata.mode(),
                r.uid,
                r.gid
            ),
            "The disk helper is installed somewhere the caller can modify: {path}. Install it root-owned before granting sudo."
        );
    }
    Ok(())
}
fn validate_context(request: &HelperRequest) -> Result<()> {
    ensure!(is_root(), "The disk helper must be invoked through sudo.");
    for (name, expected) in [("SUDO_UID", request.uid), ("SUDO_GID", request.gid)] {
        ensure!(
            badbuilder_core::disks::sudo_id_matches(std::env::var(name).ok().as_deref(), expected),
            "The disk helper caller does not match {name}."
        );
    }
    ensure_not_caller_writable(request)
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
    read_inventory(&helper_protected_paths(r)?)
}
fn helper_revalidate(r: &HelperRequest) -> Result<DiskInfo> {
    let disk = helper_inventory(r)?
        .eligible_disks
        .into_iter()
        .find(|d| d.device_path() == r.device)
        .with_context(|| {
            format!(
                "{} is not an eligible writable USB/removable disk or is a protected system device.",
                r.device
            )
        })?;
    ensure!(
        disk.identity.fingerprint == r.fingerprint,
        "The hardware identity of {} changed. Nothing was written.",
        r.device
    );
    ensure!(!disk.is_read_only, "{} is read-only.", r.device);
    Ok(disk)
}
fn lease_paths(r: &HelperRequest) -> (PathBuf, PathBuf) {
    let stem = format!("badbuilder-{}", r.fingerprint[..24].to_ascii_lowercase());
    (
        Path::new("/run/lock").join(format!("{stem}.lease.json")),
        Path::new("/run/lock").join(format!("{stem}.lock")),
    )
}
/// The per-disk operation lock: a file held with an exclusive lock, as a .NET `FileStream` opened
/// with `FileShare.None`.
fn operation_lock(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    fs2::FileExt::try_lock_exclusive(&file).map_err(|_| {
        anyhow!(
            "The process cannot access the file '{}' because it is being used by another process.",
            path.display()
        )
    })?;
    Ok(file)
}
fn read_boot_id() -> String {
    let path = Path::new("/proc/sys/kernel/random/boot_id");
    if !path.exists() {
        return String::new();
    }
    fs::read_to_string(path)
        .map(|id| id.trim().to_owned())
        .unwrap_or_default()
}
fn create_lease(path: &Path, lease: &LeaseRecord) -> Result<()> {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    serde_json::to_writer(&mut file, lease)?;
    file.flush()?;
    Ok(())
}
fn read_lease(path: &Path) -> Result<LeaseRecord> {
    ensure!(
        path.exists(),
        "No active disk lease exists for this finalize request."
    );
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    serde_json::from_reader::<_, Option<LeaseRecord>>(file)?
        .context("The active disk lease is corrupt.")
}
/// `findmnt --mountpoint`: exit 1 means not mounted; any other failure means the check itself
/// failed and must not be read as "unmounted".
fn is_mounted(mount: &Path) -> Result<bool> {
    let find = run("findmnt", &["--mountpoint", &mount.to_string_lossy()])?;
    match find.exit_code {
        0 => Ok(true),
        1 => Ok(false),
        code => bail!(
            "Could not determine whether {} is mounted. findmnt exited {code}: {}",
            mount.display(),
            find.stderr.trim()
        ),
    }
}
/// Clears a lease left by a helper that was killed: only for the same caller, when the owning
/// process is gone and any mount it left can be unmounted.
fn try_clear_stale_lease(lease_path: &Path, r: &HelperRequest) -> Result<bool> {
    let Ok(lease) = read_lease(lease_path) else {
        return Ok(false);
    };
    if lease.uid != r.uid {
        return Ok(false);
    }
    let same_boot = lease.boot_id.as_deref() == Some(read_boot_id().as_str());
    let alive = same_boot && lease.pid > 0 && Path::new(&format!("/proc/{}", lease.pid)).is_dir();
    if alive {
        return Ok(false);
    }
    if is_mounted(&lease.mount_root)?
        && run("umount", &["--", &lease.mount_root.to_string_lossy()])?.exit_code != 0
    {
        return Ok(false);
    }
    fs::remove_file(lease_path)?;
    let _ = delete_mount(&lease.mount_root, lease.uid);
    Ok(true)
}
/// `UnmountChildVolumesAsync`: longest mount points first, each distinct one once.
fn unmount_order(disk: DiskInfo) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut mount_points: Vec<String> = disk
        .volumes
        .into_iter()
        .flat_map(|v| v.mount_points)
        .filter(|mount| seen.insert(mount.clone()))
        .collect();
    mount_points
        .sort_by_key(|mount| std::cmp::Reverse(mount.chars().map(char::len_utf16).sum::<usize>()));
    mount_points
}
fn unmount_children(r: &HelperRequest, disk: DiskInfo) -> Result<DiskInfo> {
    for mount in unmount_order(disk) {
        run("umount", &["--", &mount])?.ensure_success(&format!("Unmounting {mount}"))?;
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
    let protected = helper_protected_paths(r)?;
    for _ in 0..40 {
        let inv = read_inventory(&protected)?;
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
/// `SettleDevicesAsync`: a missing or failing udevadm only means polling for the partition; a
/// timeout still fails the preparation.
fn settle_devices() -> Result<()> {
    let settled = require_executable("udevadm")
        .and_then(|file| execute("udevadm", &file, false, &["settle", "--timeout=10"], None));
    match settled {
        Err(error) if error.is::<CommandTimeout>() => Err(error),
        Err(error) => {
            eprintln!("udevadm is unavailable; polling for the new partition instead: {error}");
            Ok(())
        }
        Ok(_) => Ok(()),
    }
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
    std::os::unix::fs::chown(path, Some(uid), Some(gid)).map_err(|error| {
        anyhow!(
            "Could not assign ownership of {}. OS error {}.",
            path.display(),
            error.raw_os_error().unwrap_or(0)
        )
    })
}
fn create_mount(path: &Path, uid: u32, gid: u32) -> Result<()> {
    let root = Path::new(RUNTIME_ROOT);
    fs::create_dir_all(root)?;
    real_directory(root)?;
    owner(root, 0, 0)?;
    fs::set_permissions(root, fs::Permissions::from_mode(0o755))?;
    let uid_root = root.join(uid.to_string());
    fs::create_dir_all(&uid_root)?;
    real_directory(&uid_root)?;
    owner(&uid_root, 0, 0)?;
    fs::set_permissions(&uid_root, fs::Permissions::from_mode(0o711))?;
    ensure!(
        fs::symlink_metadata(path).is_err(),
        "The randomized USB mount directory already exists."
    );
    fs::create_dir(path)?;
    real_directory(path)?;
    owner(path, uid, gid)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}
/// `DeleteEmptyMountDirectories`.
fn delete_mount(path: &Path, uid: u32) -> Result<()> {
    if path.is_dir() {
        fs::remove_dir(path)?;
    }
    for directory in [
        Path::new(RUNTIME_ROOT).join(uid.to_string()),
        PathBuf::from(RUNTIME_ROOT),
    ] {
        if directory.is_dir() && fs::read_dir(&directory)?.next().is_none() {
            fs::remove_dir(directory)?;
        }
    }
    Ok(())
}
/// libblkid reports `LABEL` only from a root-directory volume-label entry, which the formatter does
/// not write (the label is in the boot sector), so findmnt shows none. As on Windows, only a label
/// that is actually reported must match (ADR-021).
fn label_matches(label: &str) -> bool {
    let label = label.trim();
    label.is_empty() || label.eq_ignore_ascii_case("BADUPDATE")
}
fn verify_mount(partition: &str, mount: &Path, uid: u32, gid: u32) -> Result<()> {
    let find = run(
        "findmnt",
        &[
            "--json",
            "--mountpoint",
            &mount.to_string_lossy(),
            "--output",
            "SOURCE,TARGET,OPTIONS,FSTYPE,LABEL",
        ],
    )?;
    find.ensure_success(&format!("Verifying the mount at {}", mount.display()))?;
    let v: Value = serde_json::from_str(&find.stdout)?;
    let mounts = v
        .get("filesystems")
        .and_then(Value::as_array)
        .context("findmnt did not report a filesystem.")?;
    ensure!(
        mounts.len() == 1,
        "The prepared USB mount did not identify one filesystem."
    );
    let fs = &mounts[0];
    let field = |name: &str| fs.get(name).and_then(Value::as_str).unwrap_or_default();
    let options: HashSet<&str> = field("options")
        .split(',')
        .filter(|option| !option.is_empty())
        .collect();
    let target = paths::full_path(Path::new(field("target")))?;
    let private = options.contains("umask=0077")
        || (options.contains("fmask=0077") && options.contains("dmask=0077"));
    ensure!(
        field("source") == partition
            && target == mount
            && field("fstype").eq_ignore_ascii_case("vfat")
            && label_matches(field("label"))
            && ["nodev", "nosuid", "noexec"]
                .iter()
                .all(|s| options.contains(s))
            && options.contains(format!("uid={uid}").as_str())
            && options.contains(format!("gid={gid}").as_str())
            && private,
        "The prepared USB mount did not have the expected source, filesystem, label, ownership, and safety options."
    );
    Ok(())
}
fn mount_partition(partition: &str, mount: &Path, options: &str) -> Result<ProcessResult> {
    run(
        "mount",
        &[
            "--options",
            options,
            "--",
            partition,
            &mount.to_string_lossy(),
        ],
    )
}
fn helper_prepare(r: &HelperRequest) -> Result<HelperResponse> {
    ensure_commands(&["lsblk", "findmnt", "umount", "mount"])?;
    let disk = helper_revalidate(r)?;
    let (lease_path, lock_path) = lease_paths(r);
    let _lock = operation_lock(&lock_path)?;
    ensure!(
        !lease_path.exists() || try_clear_stale_lease(&lease_path, r)?,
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
        pid: i64::from(std::process::id()),
        boot_id: Some(read_boot_id()),
    };
    create_lease(&lease_path, &lease)?;
    let mut mounted = false;
    let result = (|| -> Result<HelperResponse> {
        let disk = unmount_children(r, disk)?;
        {
            let mut device = ExclusiveDevice::open(&r.device, disk.size())?;
            // Revalidated while the exclusive handle is held: a device swapped in between the
            // first check and the open is detected here.
            let disk = helper_revalidate(r)?;
            formatter::erase_signatures(&mut device.file, disk.size())?;
            formatter::format_fat32(&mut device.file, disk.size())?;
            device.file.sync_all()?;
            device.reread_partition_table()?;
        }
        settle_devices()?;
        let partition = wait_partition(r)?;
        let disk = helper_revalidate(r)?;
        unmount_children(r, disk)?;
        create_mount(&lease.mount_root, r.uid, r.gid)?;
        let options = format!("nodev,nosuid,noexec,uid={},gid={},umask=0077", r.uid, r.gid);
        let mut output = mount_partition(&partition, &lease.mount_root, &options)?;
        if output.exit_code != 0 {
            // A desktop automounter can claim the new volume between udev settling and this
            // mount. Release that normal mount and retry once.
            let current = helper_revalidate(r)?;
            if current.volumes.iter().any(|v| !v.mount_points.is_empty()) {
                unmount_children(r, current)?;
                output = mount_partition(&partition, &lease.mount_root, &options)?;
            }
        }
        output.ensure_success(&format!("Mounting {partition}"))?;
        mounted = true;
        verify_mount(&partition, &lease.mount_root, r.uid, r.gid)?;
        Ok(HelperResponse::success(Some(lease.mount_root.clone())))
    })();
    let error = match result {
        Ok(response) => return Ok(response),
        Err(error) => error,
    };
    if mounted {
        mounted = run("umount", &["--", &lease.mount_root.to_string_lossy()])
            .map_or(true, |o| o.exit_code != 0);
    }
    if mounted {
        bail!(
            "USB preparation failed, and the target remains mounted at {}: {error}",
            lease.mount_root.display()
        )
    }
    // The lease goes before the directories: a mount directory that is not empty must never
    // keep the device locked.
    fs::remove_file(&lease_path)?;
    let _ = delete_mount(&lease.mount_root, r.uid);
    Err(error)
}
fn helper_finalize(r: &HelperRequest) -> Result<HelperResponse> {
    ensure_commands(&["findmnt", "umount", "sync"])?;
    let (lease_path, lock_path) = lease_paths(r);
    let _lock = operation_lock(&lock_path)?;
    if !lease_path.exists() {
        // A reboot, or a crash after a successful unmount, removes the /run lease while the app
        // still holds a recovery record. That is complete only when the mount is gone too.
        let expected = r
            .mount
            .as_deref()
            .context("The finalize operation requires --mount.")?;
        ensure!(
            !is_mounted(expected)?,
            "No active disk lease exists for this finalize request."
        );
        delete_mount(expected, r.uid)?;
        return Ok(HelperResponse::success(None));
    }
    let lease = read_lease(&lease_path)?;
    ensure!(
        lease.matches(r),
        "The finalize request does not match the active disk lease."
    );
    helper_revalidate(r)?;
    if is_mounted(&lease.mount_root)? {
        let mount = lease.mount_root.to_string_lossy().into_owned();
        if run("sync", &["--file-system", &mount])?.exit_code != 0 {
            return Ok(HelperResponse {
                success: false,
                mount_root: Some(lease.mount_root),
                still_mounted: true,
                error: Some("Could not flush all USB writes before unmounting.".into()),
            });
        }
        let output = run("umount", &["--", &mount])?;
        if output.exit_code != 0 {
            let stderr = output.stderr.trim();
            return Ok(HelperResponse {
                success: false,
                mount_root: Some(lease.mount_root),
                still_mounted: true,
                error: Some(if stderr.is_empty() {
                    "The USB remains mounted because normal unmounting failed. Close programs using it and retry.".into()
                } else {
                    format!("The USB remains mounted: {stderr}")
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
    use badbuilder_core::disks::parse_helper_request;
    const TOKEN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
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
    fn parser_rejects_unknown_duplicate_incomplete_and_command_line_tokens() {
        assert!(parse_helper_request(&["wipe".into()], Some(TOKEN)).is_err());
        let mut args = request();
        args.extend(["--force".into(), "true".into()]);
        assert!(parse_helper_request(&args, Some(TOKEN)).is_err());
        let mut args = request();
        args.extend(["--uid".into(), "1000".into()]);
        assert!(parse_helper_request(&args, Some(TOKEN)).is_err());
        let mut args = request();
        args.push("--mount".into());
        assert!(parse_helper_request(&args, Some(TOKEN)).is_err());
        let mut args = request();
        args.extend(["--token".into(), TOKEN.into()]);
        assert!(parse_helper_request(&args, Some(TOKEN)).is_err());
        assert!(parse_helper_request(&request(), None).is_err());
        assert!(parse_helper_request(&request(), Some("not-hex")).is_err());
    }
    #[test]
    fn parser_enforces_caller_token_and_exact_mount() -> Result<()> {
        let r = parse_helper_request(&request(), Some(TOKEN))?;
        assert_eq!(r.uid, 1000);
        let mut args = request();
        args[0] = "finalize".into();
        args.extend(["--mount".into(), "/run/badbuilder/1000/other".into()]);
        assert!(parse_helper_request(&args, Some(TOKEN)).is_err());
        let last = args.len() - 1;
        args[last] = format!("/run/badbuilder/1000/{TOKEN}");
        assert!(parse_helper_request(&args, Some(TOKEN)).is_ok());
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
        let args = helper_arguments("prepare", &id, None)?;
        assert_eq!(args[2], "--device");
        assert_eq!(args[3], id.device_path);
        assert!(!args.iter().any(|a| a == "--token"));
        Ok(())
    }
    #[test]
    fn caller_write_access_covers_owner_group_and_others() {
        assert!(caller_can_write(1000, 0, 0o755, 1000, 1000));
        assert!(caller_can_write(0, 1000, 0o775, 1000, 1000));
        assert!(caller_can_write(0, 0, 0o757, 1000, 1000));
        assert!(!caller_can_write(0, 0, 0o755, 1000, 1000));
        assert!(!caller_can_write(1000, 0, 0o555, 1000, 1000));
        assert!(!caller_can_write(0, 1000, 0o755, 1000, 1000));
    }
    #[test]
    fn leases_without_a_pid_or_boot_id_still_read() -> Result<()> {
        let lease: LeaseRecord = serde_json::from_str(
            r#"{"device":"/dev/sdb","fingerprint":"F","uid":1000,"gid":1000,"token":"t","mountRoot":"/run/badbuilder/1000/t"}"#,
        )?;
        assert_eq!(lease.pid, 0);
        assert!(lease.boot_id.is_none());
        let json = serde_json::to_string(&LeaseRecord {
            pid: 7,
            boot_id: Some("b".into()),
            ..lease
        })?;
        assert!(json.contains(r#""mountRoot":"/run/badbuilder/1000/t""#));
        assert!(json.contains(r#""pid":7"#) && json.contains(r#""bootId":"b""#));
        Ok(())
    }
    #[test]
    fn a_missing_label_passes_but_a_different_one_does_not() {
        assert!(label_matches(""));
        assert!(label_matches(" BADUPDATE "));
        assert!(label_matches("badupdate"));
        assert!(!label_matches("OTHER"));
    }
    #[test]
    fn time_spans_print_like_dotnet() {
        assert_eq!(time_span(COMMAND_TIMEOUT), "00:05:00");
        assert_eq!(time_span(Duration::from_secs(3725)), "01:02:05");
    }
    #[test]
    fn commands_report_exit_codes_and_output() -> Result<()> {
        let Ok(file) = require_executable("findmnt") else {
            return Ok(());
        };
        let found = execute("findmnt", &file, false, &["--version"], None)?;
        assert_eq!(found.exit_code, 0);
        assert!(found.stdout.contains("findmnt"));
        let missing = execute(
            "findmnt",
            &file,
            false,
            &["--mountpoint", "/nonexistent/x"],
            None,
        )?;
        assert_eq!(missing.exit_code, 1);
        assert!(missing.ensure_success("Probe").is_err());
        Ok(())
    }
}
