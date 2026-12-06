//! Live disk backends: enumeration, privileged preparation and cleanup on the running system.
use anyhow::{Result, bail};
use badbuilder_core::disks::{
    DiskIdentity, DiskInfo, FinalizeResult, PreparedTarget, parse_helper_request,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

pub fn enumerate() -> Result<Vec<DiskInfo>> {
    badbuilder_core::runtime::check_cancelled()?;
    #[cfg(target_os = "linux")]
    {
        linux::enumerate()
    }
    #[cfg(windows)]
    {
        windows::enumerate()
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        bail!("BadBuilder supports Windows and Linux only; macOS is not supported.")
    }
}
pub fn revalidate(selected: &DiskIdentity) -> Result<DiskInfo> {
    let current = enumerate()?.into_iter().find(|d| {
        if cfg!(windows) {
            d.device_path().eq_ignore_ascii_case(&selected.device_path)
        } else {
            d.device_path() == selected.device_path
        }
    });
    let Some(current) = current else {
        if cfg!(windows) {
            bail!(
                "The selected USB disk {} is no longer connected or eligible.",
                selected.device_path
            )
        }
        bail!(
            "The selected USB disk {} is disconnected, read-only, or no longer safe to use.",
            selected.device_path
        )
    };
    if !selected.is_exact_match(&current.identity) {
        bail!(
            "The identity of {} changed. Select the disk again before formatting.",
            selected.device_path
        )
    }
    Ok(current)
}
pub fn prepare(selected: &DiskIdentity) -> Result<PreparedTarget> {
    #[cfg(target_os = "linux")]
    {
        linux::prepare(selected)
    }
    #[cfg(windows)]
    {
        windows::prepare(selected)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = selected;
        bail!("Unsupported platform")
    }
}
pub fn finalize(target: &PreparedTarget) -> Result<FinalizeResult> {
    #[cfg(target_os = "linux")]
    {
        linux::finalize(target)
    }
    #[cfg(windows)]
    {
        windows::finalize(target)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = target;
        bail!("Unsupported platform")
    }
}
pub fn helper_entry(args: &[String]) -> i32 {
    let result = (|| -> Result<HelperResponse> {
        // The cleanup token arrives on standard input so other users cannot read it from the
        // process list.
        let mut token = String::new();
        std::io::stdin().read_line(&mut token)?;
        let request = parse_helper_request(args, Some(token.trim()))?;
        #[cfg(target_os = "linux")]
        {
            linux::execute_helper(&request)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = request;
            bail!("The privileged disk helper is available only on Linux.")
        }
    })();
    let response = match result {
        Ok(response) => response,
        Err(error) => {
            eprintln!("{error}");
            HelperResponse {
                success: false,
                mount_root: None,
                still_mounted: false,
                error: Some(error.to_string()),
            }
        }
    };
    match serde_json::to_string(&response) {
        Ok(json) => println!("{json}"),
        Err(error) => {
            eprintln!("{error}");
            return 4;
        }
    }
    if response.success { 0 } else { 4 }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HelperResponse {
    #[serde(default)]
    pub success: bool,
    pub mount_root: Option<PathBuf>,
    #[serde(default)]
    pub still_mounted: bool,
    pub error: Option<String>,
}
impl HelperResponse {
    #[cfg(target_os = "linux")]
    fn success(mount_root: Option<PathBuf>) -> Self {
        Self {
            success: true,
            mount_root,
            still_mounted: false,
            error: None,
        }
    }
}
pub fn effective_uid() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no arguments or preconditions.
        unsafe { libc::geteuid() }
    }
    #[cfg(not(unix))]
    {
        u32::MAX
    }
}
pub fn is_administrator() -> Result<bool> {
    #[cfg(windows)]
    {
        windows::is_administrator()
    }
    #[cfg(not(windows))]
    {
        Ok(effective_uid() == 0)
    }
}
