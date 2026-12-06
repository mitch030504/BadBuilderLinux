//! Pure parsers for util-linux inventory and protected-device ancestry.
use super::{DiskIdentity, DiskInfo, VolumeInfo, formatter};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
#[derive(Clone, Debug)]
pub struct LinuxBlockNode {
    pub path: String,
    pub name: String,
    pub parent_name: Option<String>,
    pub kind: String,
    pub size: u64,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub wwn: Option<String>,
    pub transport: Option<String>,
    pub removable: bool,
    pub hot_plug: bool,
    pub read_only: bool,
    pub file_system: Option<String>,
    pub label: Option<String>,
    pub uuid: Option<String>,
    pub md_uuid: Option<String>,
    pub mount_points: Vec<String>,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}
#[derive(Clone, Debug)]
pub struct LinuxInventory {
    pub eligible_disks: Vec<DiskInfo>,
    pub all_nodes: Vec<LinuxBlockNode>,
}
fn string(v: &Value, key: &str) -> Option<String> {
    v.get(key).filter(|v| !v.is_null()).map(|v| {
        v.as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| v.to_string())
            .trim()
            .to_owned()
    })
}
fn boolean(v: &Value, key: &str) -> bool {
    v.get(key).is_some_and(|v| {
        v.as_bool().unwrap_or_else(|| {
            v.as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .is_some_and(|n| n != 0)
                || v.as_str().is_some_and(|s| {
                    s == "1"
                        || s.trim_matches(|c: char| c.is_whitespace() || c == '\0')
                            .eq_ignore_ascii_case("true")
                })
        })
    })
}
fn parse_node(v: &Value, parent: Option<usize>, nodes: &mut Vec<LinuxBlockNode>) -> Result<usize> {
    let name = string(v, "kname")
        .or_else(|| string(v, "name"))
        .context("lsblk returned a device without a name.")?;
    let path = string(v, "path").unwrap_or_else(|| {
        if name.starts_with("/dev/") {
            name.clone()
        } else {
            format!("/dev/{name}")
        }
    });
    let mount_points = match v.get("mountpoints") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .collect(),
        Some(_) => string(v, "mountpoints")
            .filter(|s| !s.is_empty())
            .into_iter()
            .collect(),
        None => vec![],
    };
    let index = nodes.len();
    nodes.push(LinuxBlockNode {
        path,
        name,
        parent_name: string(v, "pkname"),
        kind: string(v, "type").unwrap_or_default(),
        size: string(v, "size")
            .and_then(|s| s.parse().ok())
            .unwrap_or_default(),
        model: string(v, "model"),
        serial: string(v, "serial"),
        wwn: string(v, "wwn"),
        transport: string(v, "tran"),
        removable: boolean(v, "rm"),
        hot_plug: boolean(v, "hotplug"),
        read_only: boolean(v, "ro"),
        file_system: string(v, "fstype"),
        label: string(v, "label"),
        uuid: string(v, "uuid"),
        md_uuid: string(v, "mduuid"),
        mount_points,
        parent,
        children: vec![],
    });
    if let Some(children) = v.get("children").and_then(Value::as_array) {
        for child in children {
            let child_index = parse_node(child, Some(index), nodes)?;
            nodes[index].children.push(child_index);
        }
    }
    Ok(index)
}
pub fn parse_lsblk(json: &str) -> Result<Vec<LinuxBlockNode>> {
    let v: Value = serde_json::from_str(json).context("lsblk returned malformed JSON.")?;
    let devices = v
        .get("blockdevices")
        .and_then(Value::as_array)
        .context("lsblk JSON does not contain a blockdevices array.")?;
    let mut nodes = vec![];
    for device in devices {
        parse_node(device, None, &mut nodes)?;
    }
    Ok(nodes)
}
fn whole_disk(nodes: &[LinuxBlockNode], mut index: usize) -> Result<usize> {
    let mut seen = HashSet::new();
    while let Some(parent) = nodes[index].parent {
        if !seen.insert(index) {
            bail!("lsblk returned cyclic device ancestry.")
        }
        index = parent;
    }
    Ok(index)
}
fn at_or_below(path: &str, target: &str) -> bool {
    path == target
        || path.starts_with(&if target == "/" {
            "/".into()
        } else {
            format!("{}/", target.trim_end_matches('/'))
        })
}
fn protected_mounts(v: &Value, paths: &[String], result: &mut Vec<String>) -> Result<()> {
    if let Some(filesystems) = v.as_array() {
        for fs in filesystems {
            if let (Some(source), Some(target)) = (string(fs, "source"), string(fs, "target"))
                && let Some(target) = crate::paths::resolve_real_path(&target)
                && paths.iter().any(|p| at_or_below(p, &target))
            {
                result.push(source);
            }
            if let Some(children) = fs.get("children") {
                protected_mounts(children, paths, result)?;
            }
        }
    }
    Ok(())
}
/// `LinuxDiskInventory.Parse`. `stable_id` names a disk from /dev/disk/by-id.
pub fn parse(
    lsblk: &str,
    findmnt: &str,
    swaps: &str,
    protected_paths: &[String],
    stable_id: &dyn Fn(&str) -> Option<String>,
) -> Result<LinuxInventory> {
    let mut nodes = parse_lsblk(lsblk)?;
    let mut by_name = HashMap::new();
    for (i, n) in nodes.iter().enumerate() {
        by_name.entry(n.name.clone()).or_insert(i);
    }
    for i in 0..nodes.len() {
        if nodes[i].parent.is_none()
            && let Some(name) = nodes[i]
                .parent_name
                .as_deref()
                .and_then(|s| Path::new(s).file_name())
                .and_then(|s| s.to_str())
            && let Some(&parent) = by_name.get(name)
            && parent != i
        {
            nodes[i].parent = Some(parent);
            if !nodes[parent].children.contains(&i) {
                nodes[parent].children.push(i);
            }
        }
    }
    let mut by_device = HashMap::new();
    for (i, n) in nodes.iter().enumerate() {
        by_device.insert(n.path.clone(), i);
        if let Some(name) = Path::new(&n.name).file_name() {
            by_device.insert(format!("/dev/{}", name.to_string_lossy()), i);
        }
        by_device.insert(n.name.clone(), i);
    }
    // Every protected path with its links followed, once each.
    let mut paths: Vec<String> = Vec::new();
    for path in
        protected_paths
            .iter()
            .map(String::as_str)
            .chain(["/", "/boot", "/boot/efi", "/home"])
    {
        if let Some(real) = crate::paths::resolve_real_path(path)
            && !paths.contains(&real)
        {
            paths.push(real);
        }
    }
    let mounts: Value =
        serde_json::from_str(findmnt).context("findmnt returned malformed JSON.")?;
    let mut sources = vec![];
    let Some(fs) = mounts.get("filesystems").filter(|fs| fs.is_array()) else {
        bail!("findmnt JSON does not contain a filesystems array.");
    };
    protected_mounts(fs, &paths, &mut sources)?;
    let mut protected = HashSet::new();
    let mut protected_uuids: HashSet<String> = HashSet::new();
    // mdraid reports MD_UUID on the members while the mounted device is the array above them.
    let add_uuids = |index: usize, uuids: &mut HashSet<String>| {
        let mut current = Some(index);
        while let Some(i) = current {
            for uuid in [&nodes[i].uuid, &nodes[i].md_uuid].into_iter().flatten() {
                if !uuid.trim().is_empty() {
                    uuids.insert(uuid.to_lowercase());
                }
            }
            current = nodes[i].parent;
        }
    };
    let (mut swap_sources, mut mount_sources) = (Vec::new(), Vec::new());
    for source in sources {
        let source = source.split('[').next().unwrap_or(&source).to_owned();
        mount_sources.push(source);
    }
    for line in swaps.lines().skip(1) {
        if let Some(source) = line.split_whitespace().next()
            && source.starts_with("/dev/")
        {
            swap_sources.push(source.split('[').next().unwrap_or(source).to_owned());
        }
    }
    for source in mount_sources {
        if let Some(&i) = by_device.get(&source) {
            protected.insert(whole_disk(&nodes, i)?);
            add_uuids(i, &mut protected_uuids);
        }
    }
    for (i, node) in nodes.iter().enumerate() {
        let protects_mount = node.mount_points.iter().any(|target| {
            crate::paths::resolve_real_path(target)
                .is_some_and(|target| paths.iter().any(|p| at_or_below(p, &target)))
        });
        if protects_mount {
            protected.insert(whole_disk(&nodes, i)?);
            add_uuids(i, &mut protected_uuids);
        }
    }
    for source in swap_sources {
        if let Some(&i) = by_device.get(&source) {
            protected.insert(whole_disk(&nodes, i)?);
            add_uuids(i, &mut protected_uuids);
        }
    }
    for (i, node) in nodes.iter().enumerate() {
        if node
            .file_system
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("swap"))
        {
            protected.insert(whole_disk(&nodes, i)?);
            add_uuids(i, &mut protected_uuids);
        }
    }
    // Multi-device filesystems (btrfs, mdraid) expose the same UUID on every member.
    for (i, node) in nodes.iter().enumerate() {
        let shares = [&node.uuid, &node.md_uuid]
            .into_iter()
            .flatten()
            .any(|uuid| !uuid.trim().is_empty() && protected_uuids.contains(&uuid.to_lowercase()));
        if shares {
            protected.insert(whole_disk(&nodes, i)?);
        }
    }
    let mut eligible_disks = vec![];
    for (i, disk) in nodes.iter().enumerate().filter(|(_, n)| n.kind == "disk") {
        let external = disk
            .transport
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("usb"))
            // HOTPLUG is set on many internal SATA ports, so it is not evidence of a removable
            // device.
            || disk.removable;
        if !external
            || disk.read_only
            || !formatter::is_supported_disk_size(disk.size)
            || protected.contains(&i)
        {
            continue;
        }
        let stable = stable_id(&disk.path);
        let blank = |value: &Option<String>| value.as_deref().is_none_or(|v| v.trim().is_empty());
        if blank(&disk.serial) && blank(&disk.wwn) && blank(&stable) {
            // Two identical sticks without a hardware or by-id name are indistinguishable, so a
            // swap after confirmation could not be detected.
            continue;
        }
        let identity = DiskIdentity::create(
            &disk.path,
            disk.model.as_deref().or(Some(&disk.name)),
            disk.serial.as_deref(),
            disk.wwn.as_deref(),
            disk.size,
            disk.transport.as_deref(),
            stable.as_deref(),
        )?;
        let mut volumes = vec![];
        let mut pending: Vec<usize> = disk.children.iter().rev().copied().collect();
        let mut seen = HashSet::new();
        while let Some(index) = pending.pop() {
            if !seen.insert(index) {
                bail!("lsblk returned cyclic device ancestry.")
            }
            let node = &nodes[index];
            if node.kind != "disk" {
                volumes.push(VolumeInfo {
                    device_path: node.path.clone(),
                    kind: node.kind.clone(),
                    file_system: node.file_system.clone(),
                    label: node.label.clone(),
                    mount_points: node.mount_points.clone(),
                });
            }
            pending.extend(node.children.iter().rev().copied());
        }
        eligible_disks.push(DiskInfo {
            identity,
            is_removable: disk.removable,
            is_hot_plug: disk.hot_plug,
            is_read_only: disk.read_only,
            volumes,
        });
    }
    Ok(LinuxInventory {
        eligible_disks,
        all_nodes: nodes,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    const LSBLK: &str = r#"{"blockdevices":[{"name":"/dev/sda","kname":"sda","path":"/dev/sda","type":"disk","size":2000000000,"model":"System USB","serial":"SYS","tran":"usb","rm":true,"hotplug":true,"ro":false,"children":[{"name":"/dev/sda2","kname":"sda2","type":"part","size":1900000000,"fstype":"ext4","mountpoints":["/"]}]},{"name":"/dev/sdb","kname":"sdb","path":"/dev/sdb","type":"disk","size":2000000000,"model":"Safe USB","serial":"SAFE","wwn":"WWN-SAFE","tran":"usb","rm":true,"hotplug":true,"ro":false,"children":[{"name":"/dev/sdb1","kname":"sdb1","type":"part","size":1900000000,"fstype":"vfat","label":"OLD","mountpoints":["/media/usb"]}]},{"name":"sdc","type":"disk","size":3000000000,"tran":"usb","ro":true},{"name":"nvme0n1","type":"disk","size":4000000000,"tran":"nvme"}]}"#;
    #[test]
    fn offers_only_writable_non_system_usb() -> Result<()> {
        let inv = parse(
            LSBLK,
            r#"{"filesystems":[{"source":"/dev/sda2","target":"/","children":[{"source":"/dev/sda2[/home]","target":"/home"}]}]}"#,
            "Filename Type Size Used Priority\n",
            &["/workspace".into()],
            &|_| None,
        )?;
        assert_eq!(inv.eligible_disks.len(), 1);
        let disk = &inv.eligible_disks[0];
        assert_eq!(disk.device_path(), "/dev/sdb");
        assert_eq!(disk.name(), "Safe USB");
        assert_eq!(disk.volumes[0].mount_points, ["/media/usb"]);
        Ok(())
    }
    #[test]
    fn excludes_swap_and_mounts_even_if_findmnt_cannot_map() -> Result<()> {
        let inv = parse(
            LSBLK,
            r#"{"filesystems":[{"source":"unmapped-root","target":"/"}]}"#,
            "Filename Type Size Used Priority\n/dev/sdb1 partition 1 0 -2\n",
            &[],
            &|_| None,
        )?;
        assert!(inv.eligible_disks.is_empty());
        Ok(())
    }
    #[test]
    fn malformed_inventory_fails_closed() {
        assert!(parse("{}", "{}", "", &[], &|_| None).is_err());
        assert!(parse(LSBLK, "invalid", "", &[], &|_| None).is_err());
    }
    #[test]
    #[cfg(unix)]
    fn protects_flat_parent_ancestry() -> Result<()> {
        let json = r#"{"blockdevices":[{"name":"sdb","type":"disk","size":"2000000000","tran":"usb","rm":"1","serial":"S"},{"name":"sdb1","pkname":"sdb","type":"part","mountpoints":["/work"]}]}"#;
        assert!(
            parse(
                json,
                r#"{"filesystems":[]}"#,
                "",
                &["/work/project".into()],
                &|_| None
            )?
            .eligible_disks
            .is_empty()
        );
        Ok(())
    }
    #[test]
    fn needs_an_identity_and_protects_every_member_of_a_shared_uuid() -> Result<()> {
        let json = r#"{"blockdevices":[
            {"name":"sdb","path":"/dev/sdb","type":"disk","size":"2000000000","tran":"usb","rm":"1"},
            {"name":"sdc","path":"/dev/sdc","type":"disk","size":"2000000000","tran":"usb","rm":"1","serial":"C",
             "children":[{"name":"sdc1","path":"/dev/sdc1","type":"part","uuid":"POOL"}]},
            {"name":"sdd","path":"/dev/sdd","type":"disk","size":"2000000000","tran":"usb","rm":"1","serial":"D",
             "children":[{"name":"sdd1","path":"/dev/sdd1","type":"part","uuid":"pool","mountpoints":["/"]}]},
            {"name":"sde","path":"/dev/sde","type":"disk","size":"2000000000","hotplug":"1","serial":"E"}]}"#;
        let found = |stable: &dyn Fn(&str) -> Option<String>| -> Result<Vec<String>> {
            Ok(parse(json, r#"{"filesystems":[]}"#, "", &[], stable)?
                .eligible_disks
                .iter()
                .map(|disk| disk.device_path().to_owned())
                .collect())
        };
        // sdb has no serial, WWN or by-id name; sdc shares the root pool's UUID; sde is only hot-plug.
        assert!(found(&|_| None)?.is_empty());
        assert_eq!(
            found(&|path| (path == "/dev/sdb").then(|| "usb-Stick".into()))?,
            ["/dev/sdb"]
        );
        Ok(())
    }
}
