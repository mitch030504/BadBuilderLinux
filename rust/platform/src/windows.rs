//! Windows uses WMI for ancestry and Win32 volume locks for exclusive formatting.
use anyhow::{Context, Result, bail, ensure};
use badbuilder_core::disks::{DiskIdentity, DiskInfo, PreparedTarget, VolumeInfo, formatter};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    os::windows::io::{AsRawHandle, FromRawHandle},
    path::PathBuf,
    ptr, thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE},
    Security::{AllocateAndInitializeSid, CheckTokenMembership, FreeSid, SID_IDENTIFIER_AUTHORITY},
    Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
    System::{
        IO::DeviceIoControl,
        Ioctl::{FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, IOCTL_DISK_UPDATE_PROPERTIES},
    },
};
use wmi::WMIConnection;
type Row = HashMap<String, Value>;
fn text(row: &Row, key: &str) -> Option<String> {
    row.get(key).filter(|v| !v.is_null()).map(|v| {
        v.as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| v.to_string())
            .trim()
            .to_owned()
    })
}
fn number(row: &Row, key: &str) -> Option<u64> {
    text(row, key).and_then(|s| s.parse().ok())
}
fn flag(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(|v| {
        v.as_bool().unwrap_or_else(|| {
            v.as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("true") || s == "1")
        })
    })
}
fn escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "\\'")
}
fn query(connection: &WMIConnection, wql: impl AsRef<str>) -> Result<Vec<Row>> {
    Ok(connection.raw_query(wql)?)
}
fn system_disks(connection: &WMIConnection) -> Result<HashSet<u64>> {
    let rows = query(connection, "SELECT SystemDrive FROM Win32_OperatingSystem")?;
    let drive = rows
        .iter()
        .filter_map(|r| text(r, "SystemDrive"))
        .find(|s| !s.is_empty())
        .context("Windows did not report its system drive, so no target disks will be offered.")?;
    let rows = query(
        connection,
        format!(
            "ASSOCIATORS OF {{Win32_LogicalDisk.DeviceID='{}'}} WHERE AssocClass=Win32_LogicalDiskToPartition",
            escape(&drive)
        ),
    )?;
    let disks: HashSet<u64> = rows.iter().filter_map(|r| number(r, "DiskIndex")).collect();
    ensure!(
        !disks.is_empty(),
        "Windows system-disk ancestry could not be resolved, so no target disks will be offered."
    );
    Ok(disks)
}
fn modern_flags() -> Result<HashMap<u64, Row>> {
    let connection = WMIConnection::with_namespace_path("ROOT\\Microsoft\\Windows\\Storage")?;
    Ok(query(
        &connection,
        "SELECT Number, IsReadOnly, IsOffline, IsSystem, IsBoot FROM MSFT_Disk",
    )?
    .into_iter()
    .filter_map(|r| number(&r, "Number").map(|n| (n, r)))
    .collect())
}
fn volumes(connection: &WMIConnection, index: u64) -> Result<Vec<VolumeInfo>> {
    let partitions = query(
        connection,
        format!(
            "ASSOCIATORS OF {{Win32_DiskDrive.DeviceID='\\\\.\\PHYSICALDRIVE{index}'}} WHERE AssocClass=Win32_DiskDriveToDiskPartition"
        ),
    )?;
    let mut result = vec![];
    for partition in partitions {
        let id = text(&partition, "DeviceID").unwrap_or_else(|| format!("Disk #{index} partition"));
        let logical = query(
            connection,
            format!(
                "ASSOCIATORS OF {{Win32_DiskPartition.DeviceID='{}'}} WHERE AssocClass=Win32_LogicalDiskToPartition",
                escape(&id)
            ),
        )?;
        let mut mount_points = vec![];
        let mut file_system = None;
        let mut label = None;
        for row in logical {
            if let Some(letter) = text(&row, "DeviceID").filter(|s| !s.is_empty()) {
                mount_points.push(format!("{letter}\\"));
            }
            file_system = file_system.or_else(|| text(&row, "FileSystem"));
            label = label.or_else(|| text(&row, "VolumeName"));
        }
        result.push(VolumeInfo {
            device_path: id,
            kind: "part".into(),
            file_system,
            label,
            mount_points,
        });
    }
    Ok(result)
}
pub(super) fn enumerate() -> Result<Vec<DiskInfo>> {
    let connection = WMIConnection::new()?;
    let mut protected = system_disks(&connection)?;
    // Older Windows installations may not expose MSFT_Disk; Win32 system ancestry remains mandatory.
    let modern = modern_flags().unwrap_or_default();
    for (number, row) in &modern {
        if flag(row, "IsSystem") || flag(row, "IsBoot") {
            protected.insert(*number);
        }
    }
    let mut result = vec![];
    for row in query(&connection, "SELECT * FROM Win32_DiskDrive")? {
        badbuilder_core::runtime::check_cancelled()?;
        let index = number(&row, "Index").context("Windows returned a disk without an index.")?;
        if protected.contains(&index) {
            continue;
        }
        let device = text(&row, "DeviceID").unwrap_or_else(|| format!(r"\\.\PhysicalDrive{index}"));
        let model = text(&row, "Model").unwrap_or_else(|| format!("Disk {index}"));
        let serial = text(&row, "SerialNumber");
        let stable = text(&row, "PNPDeviceID");
        let size = number(&row, "Size").unwrap_or_default();
        let transport = text(&row, "InterfaceType").unwrap_or_default();
        let media = text(&row, "MediaType").unwrap_or_default();
        let removable = transport.eq_ignore_ascii_case("USB")
            || media.to_ascii_lowercase().contains("removable");
        let read_only = modern.get(&index).is_some_and(|r| flag(r, "IsReadOnly"));
        let offline = modern.get(&index).is_some_and(|r| flag(r, "IsOffline"));
        if !removable || read_only || offline || !formatter::is_supported_disk_size(size) {
            continue;
        }
        let identity = DiskIdentity::create(
            &device,
            Some(&model),
            serial.as_deref(),
            None,
            size,
            Some(&transport),
            stable.as_deref(),
        )?;
        result.push(DiskInfo {
            identity,
            is_removable: true,
            is_hot_plug: true,
            is_read_only: read_only,
            volumes: volumes(&connection, index)?,
        });
    }
    Ok(result)
}
fn disk_index(path: &str) -> Result<u64> {
    let marker = "physicaldrive";
    let lower = path.to_ascii_lowercase();
    let offset = lower
        .rfind(marker)
        .with_context(|| format!("Unexpected Windows disk path: {path}"))?;
    path[offset + marker.len()..]
        .parse()
        .with_context(|| format!("Unexpected Windows disk path: {path}"))
}
fn open_raw(path: &str, writable: bool) -> Result<File> {
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    ensure!(!path.contains('\0'), "Invalid Windows device path.");
    // SAFETY: NUL-terminated UTF-16 lives through the call; no optional pointers are supplied.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_READ | if writable { GENERIC_WRITE } else { 0 },
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("Could not open {path}"));
    }
    // SAFETY: CreateFileW returned a fresh, valid owned handle; File will close it exactly once.
    Ok(unsafe { File::from_raw_handle(handle) })
}
fn ioctl(file: &File, code: u32, description: &str) -> Result<()> {
    let mut returned = 0;
    // SAFETY: file owns a live handle; these IOCTLs have no input/output buffers; returned is writable.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            code,
            ptr::null(),
            0,
            ptr::null_mut(),
            0,
            &mut returned,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| description.to_owned());
    }
    Ok(())
}
fn drive_letters(index: u64) -> Result<Vec<String>> {
    let connection = WMIConnection::new()?;
    Ok(volumes(&connection, index)?
        .into_iter()
        .flat_map(|v| v.mount_points)
        .map(|p| p.trim_end_matches('\\').to_owned())
        .collect())
}
pub(super) fn prepare(selected: &DiskIdentity) -> Result<PreparedTarget> {
    let current = crate::revalidate(selected)?;
    let index = disk_index(current.device_path())?;
    let mut locks = vec![];
    for letter in drive_letters(index)? {
        let handle = open_raw(&format!(r"\\.\{}", letter.trim_end_matches('\\')), true)?;
        ioctl(
            &handle,
            FSCTL_LOCK_VOLUME,
            &format!("Could not lock volume {letter}. Close applications using it and retry."),
        )?;
        ioctl(
            &handle,
            FSCTL_DISMOUNT_VOLUME,
            &format!("Could not dismount volume {letter}"),
        )?;
        locks.push(handle);
    }
    crate::revalidate(selected)?;
    {
        let mut raw = open_raw(current.device_path(), true)?;
        formatter::format_fat32(&mut raw, current.size())?;
        raw.sync_all()?;
    }
    drop(locks);
    {
        let raw = open_raw(&format!(r"\\.\PhysicalDrive{index}"), false)?;
        ioctl(
            &raw,
            IOCTL_DISK_UPDATE_PROPERTIES,
            &format!("Could not refresh the partition table for PhysicalDrive{index}"),
        )?;
    }
    for _ in 0..20 {
        if let Some(letter) = drive_letters(index)?.first() {
            return Ok(PreparedTarget {
                mount_root: PathBuf::from(format!("{letter}\\")),
                identity: current.identity,
                backend: "windows".into(),
                cleanup_token: String::new(),
                requires_finalize: false,
            });
        }
        thread::sleep(Duration::from_millis(250));
    }
    bail!("PhysicalDrive{index} was formatted, but Windows did not assign it a drive letter.")
}
pub(super) fn is_administrator() -> Result<bool> {
    let nt = SID_IDENTIFIER_AUTHORITY {
        Value: [0, 0, 0, 0, 0, 5],
    };
    let mut sid = ptr::null_mut();
    // SAFETY: authority and output pointer are valid; builtin Administrators SID has these two subauthorities.
    let ok = unsafe { AllocateAndInitializeSid(&nt, 2, 32, 544, 0, 0, 0, 0, 0, 0, &mut sid) };
    ensure!(
        ok != 0,
        "Could not allocate Administrators SID: {}",
        std::io::Error::last_os_error()
    );
    let mut member = 0;
    // SAFETY: sid was allocated above; null token checks current effective token; member is writable.
    let ok = unsafe { CheckTokenMembership(ptr::null_mut(), sid, &mut member) };
    let error = std::io::Error::last_os_error();
    // SAFETY: matching allocator/deallocator; SID is no longer used afterwards.
    unsafe { FreeSid(sid) };
    if ok == 0 {
        return Err(error).context("Could not check Windows administrator membership");
    }
    Ok(member != 0)
}
