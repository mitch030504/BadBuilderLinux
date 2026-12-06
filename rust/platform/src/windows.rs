//! Windows uses WMI for ancestry and Win32 volume locks for exclusive formatting.
use anyhow::{Context, Result, anyhow, bail, ensure};
use badbuilder_core::disks::{
    DiskIdentity, DiskInfo, FinalizeResult, PreparedTarget, VolumeInfo, formatter,
    windows::{parse_disk_index, select_prepared_drive_letter, to_device_path},
};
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
    Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, FlushFileBuffers, GetFileSizeEx,
        OPEN_EXISTING,
    },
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
/// `GetModernDiskFlags`: without MSFT_Disk the system-disk and read-only flags cannot be
/// trusted, so no disk is offered rather than guessing.
fn modern_flags() -> Result<HashMap<u64, Row>> {
    let rows = (|| -> Result<Vec<Row>> {
        let connection = WMIConnection::with_namespace_path("ROOT\\Microsoft\\Windows\\Storage")?;
        query(
            &connection,
            "SELECT Number, IsReadOnly, IsOffline, IsSystem, IsBoot, UniqueId FROM MSFT_Disk",
        )
    })()
    .context(
        "Windows storage metadata (MSFT_Disk) is unavailable, so no target disks will be offered.",
    )?;
    Ok(rows
        .into_iter()
        .filter_map(|r| number(&r, "Number").map(|n| (n, r)))
        .collect())
}
fn volumes(connection: &WMIConnection, index: i64) -> Result<Vec<VolumeInfo>> {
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
fn blank(value: Option<&str>) -> bool {
    value.is_none_or(|value| value.trim().is_empty())
}
pub(super) fn enumerate() -> Result<Vec<DiskInfo>> {
    let connection = WMIConnection::new()?;
    let mut protected = system_disks(&connection)?;
    let modern = modern_flags()?;
    for (number, row) in &modern {
        if flag(row, "IsSystem") || flag(row, "IsBoot") {
            protected.insert(*number);
        }
    }
    let mut result = vec![];
    for row in query(&connection, "SELECT * FROM Win32_DiskDrive")? {
        badbuilder_core::runtime::check_cancelled()?;
        // A missing index would otherwise read as 0 and map an unknown disk onto PhysicalDrive0.
        let Some(index) = number(&row, "Index") else {
            continue;
        };
        if protected.contains(&index) {
            continue;
        }
        let device = text(&row, "DeviceID").unwrap_or_else(|| format!(r"\\.\PhysicalDrive{index}"));
        let model = text(&row, "Model").unwrap_or_else(|| format!("Disk {index}"));
        let serial = text(&row, "SerialNumber");
        let flags = modern.get(&index);
        let stable = flags
            .and_then(|r| text(r, "UniqueId"))
            .filter(|id| !id.trim().is_empty())
            .or_else(|| text(&row, "PNPDeviceID"));
        let size = number(&row, "Size").unwrap_or_default();
        let bytes_per_sector = number(&row, "BytesPerSector").unwrap_or(512);
        let transport = text(&row, "InterfaceType").unwrap_or_default();
        let media = text(&row, "MediaType").unwrap_or_default();
        let removable = transport.eq_ignore_ascii_case("USB")
            || media.to_ascii_lowercase().contains("removable");
        let read_only = flags.is_some_and(|r| flag(r, "IsReadOnly"));
        let offline = flags.is_some_and(|r| flag(r, "IsOffline"));
        // The formatter writes a 512-byte-sector BPB that a 4Kn device could not use.
        if !removable
            || read_only
            || offline
            || bytes_per_sector != 512
            || !formatter::is_supported_disk_size(size)
        {
            continue;
        }
        if blank(serial.as_deref()) && blank(stable.as_deref()) {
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
            volumes: volumes(&connection, i64::try_from(index)?)?,
        });
    }
    Ok(result)
}
fn last_error() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}
/// Opens a device or volume path; the error is the Win32 error code.
fn open_raw(path: &str, writable: bool) -> std::result::Result<File, i32> {
    if path.contains('\0') {
        return Err(123); // ERROR_INVALID_NAME
    }
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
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
        return Err(last_error());
    }
    // SAFETY: CreateFileW returned a fresh, valid owned handle; File will close it exactly once.
    Ok(unsafe { File::from_raw_handle(handle) })
}
/// Runs an IOCTL without buffers; the error is the Win32 error code.
fn ioctl(file: &File, code: u32) -> std::result::Result<(), i32> {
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
    if ok == 0 { Err(last_error()) } else { Ok(()) }
}
/// `GetVolumeAccessPaths`: every access path (drive letters, mounted folders, volume GUIDs) of
/// the disk's partitions.
fn volume_access_paths(index: i32) -> Result<Vec<String>> {
    let connection = WMIConnection::with_namespace_path("ROOT\\Microsoft\\Windows\\Storage")?;
    let rows = query(
        &connection,
        format!("SELECT AccessPaths FROM MSFT_Partition WHERE DiskNumber = {index}"),
    )?;
    Ok(rows
        .iter()
        .filter_map(|row| row.get("AccessPaths").and_then(Value::as_array))
        .flatten()
        .filter_map(Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .map(str::to_owned)
        .collect())
}
/// `VolumeLock.Create`: an exclusive lock and dismount, held until the format is done.
fn lock_volume(access_path: &str) -> Result<File> {
    let handle = open_raw(&to_device_path(access_path), true).map_err(|code| {
        anyhow!("Could not open volume {access_path} for locking. Win32 error {code}.")
    })?;
    ioctl(&handle, FSCTL_LOCK_VOLUME).map_err(|code| {
        anyhow!(
            "Could not lock volume {access_path}. Close applications using it and retry. Win32 error {code}."
        )
    })?;
    ioctl(&handle, FSCTL_DISMOUNT_VOLUME)
        .map_err(|code| anyhow!("Could not dismount volume {access_path}. Win32 error {code}."))?;
    Ok(handle)
}
/// `RefreshAndFindDriveLetterAsync`: the disk is revalidated on every attempt, so a replacement
/// device reusing the formatted disk's index can never become the copy destination.
fn refresh_and_find_drive_letter(expected: &DiskIdentity) -> Result<PathBuf> {
    let revalidated = crate::revalidate(expected)?;
    let device = revalidated.device_path().to_owned();
    let index = parse_disk_index(&device)?;
    {
        let handle = open_raw(&device, false)
            .map_err(|code| anyhow!("Could not refresh {device}. Win32 error {code}."))?;
        ioctl(&handle, IOCTL_DISK_UPDATE_PROPERTIES).map_err(|code| {
            anyhow!("Could not refresh the partition table for {device}. Win32 error {code}.")
        })?;
    }
    for _ in 0..20 {
        let current = crate::revalidate(expected)?;
        let current_index = parse_disk_index(current.device_path())?;
        let connection = WMIConnection::new()?;
        if let Some(root) =
            select_prepared_drive_letter(&volumes(&connection, i64::from(current_index))?)?
        {
            return Ok(PathBuf::from(root));
        }
        thread::sleep(Duration::from_millis(250));
    }
    bail!(
        "PhysicalDrive{index} was formatted, but Windows did not expose exactly one FAT32 BADUPDATE volume with a drive letter."
    )
}
pub(super) fn prepare(selected: &DiskIdentity) -> Result<PreparedTarget> {
    let current = crate::revalidate(selected)?;
    let index = parse_disk_index(current.device_path())?;
    let access_paths = volume_access_paths(index)?;
    let partitions = volumes(&WMIConnection::new()?, i64::from(index))?.len();
    ensure!(
        partitions == 0 || !access_paths.is_empty(),
        "Windows did not report any volume access paths for {}, so its volumes cannot be locked.",
        current.device_path()
    );
    let mut locks = vec![];
    for access_path in &access_paths {
        locks.push(lock_volume(access_path)?);
    }
    // Revalidated after every volume is locked, to narrow disconnect and replug races.
    crate::revalidate(selected)?;
    {
        let mut raw = open_raw(current.device_path(), true).map_err(|code| {
            anyhow!(
                "Could not open {} for writing. Win32 error {code}.",
                current.device_path()
            )
        })?;
        // The handle, not WMI, decides the size: a counterfeit-capacity stick reports more than
        // it can address.
        let mut actual = 0i64;
        // SAFETY: raw owns a live handle and actual is writable for the call.
        let ok = unsafe { GetFileSizeEx(raw.as_raw_handle(), &mut actual) };
        ensure!(
            ok != 0 && u64::try_from(actual).ok() == Some(current.size()),
            "The size of {} changed after it was selected. Select the disk again.",
            current.device_path()
        );
        formatter::format_fat32(&mut raw, current.size())?;
        raw.sync_all()?;
    }
    drop(locks);
    let mount_root = refresh_and_find_drive_letter(&current.identity)?;
    Ok(PreparedTarget {
        mount_root,
        identity: current.identity,
        backend: "windows".into(),
        cleanup_token: uuid::Uuid::new_v4().simple().to_string(),
        requires_finalize: true,
    })
}
/// Flushes the prepared volume so every write reaches the stick before it is ejected.
pub(super) fn finalize(target: &PreparedTarget) -> Result<FinalizeResult> {
    let mount = target.mount_root.to_string_lossy();
    let failed = |error: String| FinalizeResult {
        success: false,
        still_mounted: false,
        error: Some(error),
    };
    let handle = match open_raw(&to_device_path(&mount), true) {
        Ok(handle) => handle,
        Err(code) => {
            return Ok(failed(format!(
                "Could not open {mount} to flush it. Win32 error {code}."
            )));
        }
    };
    // SAFETY: handle owns a live volume handle for the duration of the call.
    if unsafe { FlushFileBuffers(handle.as_raw_handle()) } == 0 {
        return Ok(failed(format!(
            "Could not flush {mount}. Win32 error {}.",
            last_error()
        )));
    }
    Ok(FinalizeResult {
        success: true,
        still_mounted: false,
        error: None,
    })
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
