use anyhow::{Result, bail};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

static CANCELLED: AtomicBool = AtomicBool::new(false);
static BLOCKED: AtomicBool = AtomicBool::new(false);
static LOG: Mutex<Option<File>> = Mutex::new(None);
static QUIET: AtomicBool = AtomicBool::new(false);

/// Progress lines the reference prints from inside its services (`Controls.WriteInfo` and
/// `WriteWarning`). A caller that renders nothing, such as the verification adapter, turns them off.
pub fn set_quiet(quiet: bool) {
    QUIET.store(quiet, Ordering::SeqCst);
}
pub fn info(message: &str) {
    if !QUIET.load(Ordering::SeqCst) {
        println!("[*] {message}");
    }
}
pub fn warn(message: &str) {
    if !QUIET.load(Ordering::SeqCst) {
        println!("[!] {message}");
    }
}

pub fn initialize() -> Result<PathBuf> {
    let root = crate::paths::cache_root()?.join("logs");
    std::fs::create_dir_all(&root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
    }
    let path = root.join(format!(
        "badbuilder-{}-{}.log",
        chrono::Local::now().format("%Y%m%d-%H%M%S"),
        std::process::id()
    ));
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    if let Ok(mut log) = LOG.lock() {
        *log = Some(file);
    }
    ctrlc::set_handler(|| {
        if !BLOCKED.load(Ordering::SeqCst) {
            CANCELLED.store(true, Ordering::SeqCst);
        }
    })?;
    Ok(path)
}

pub fn log(message: &str) {
    if let Ok(mut guard) = LOG.lock()
        && let Some(file) = guard.as_mut()
    {
        let _ = writeln!(file, "{} {message}", chrono::Utc::now().to_rfc3339());
    }
}

pub fn is_cancelled() -> bool {
    CANCELLED.load(Ordering::SeqCst) && !BLOCKED.load(Ordering::SeqCst)
}

pub fn check_cancelled() -> Result<()> {
    if is_cancelled() {
        bail!("Operation cancelled before destructive disk preparation began.");
    }
    Ok(())
}

/// A helper owns cleanup itself and must not be interrupted while writing disk metadata.
pub fn protect_helper_from_interrupts() -> Result<()> {
    ctrlc::set_handler(|| {})?;
    Ok(())
}

pub struct CancellationBlock;

impl CancellationBlock {
    pub fn new() -> Self {
        BLOCKED.store(true, Ordering::SeqCst);
        Self
    }
}

impl Default for CancellationBlock {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for CancellationBlock {
    fn drop(&mut self) {
        BLOCKED.store(false, Ordering::SeqCst);
    }
}
