//! FAT32 formatting with the layout the reference app gets from DiscUtils 1.0.89
//! (`BiosPartitionTable.Initialize` + `FatFileSystem.FormatPartition`) followed by its own
//! FSInfo and backup boot sector. The geometry follows what is already on the disk, as there.
use anyhow::{Result, bail, ensure};
use std::io::{Read, Seek, SeekFrom, Write};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MINIMUM_DISK_SIZE: u64 = 1024 * 1024 * 1024;
pub const MAXIMUM_DISK_SIZE: u64 = i32::MAX as u64 * 512;
const SECTOR: i64 = 512;
const ONE_MIB: i64 = 1024 * 1024;
const MIN_GPT_DISK_SIZE: i64 = 128 << 10;
const LABEL: &[u8; 11] = b"BADUPDATE  ";

pub fn is_supported_disk_size(size: u64) -> bool {
    (MINIMUM_DISK_SIZE..=MAXIMUM_DISK_SIZE).contains(&size)
}

/// `DiskFormatter.Fat32Layout`: the geometry and FAT sizing `format_fat32` produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fat32Layout {
    pub heads: i64,
    pub cylinders: i64,
    pub sector_count: i64,
    pub sectors_per_cluster: i64,
    pub cluster_size: i64,
    pub fat_size_sectors: i64,
    pub data_sectors: i64,
    pub total_data_clusters: i64,
}

/// `DiskFormatter.TryGetFat32Layout`: the layout of a blank disk (signatures erased first), used
/// to plan what fits before anything is written.
pub fn fat32_layout(size: u64) -> Option<Fat32Layout> {
    if !is_supported_disk_size(size) {
        return None;
    }
    let disk = i64::try_from(size).ok()?;
    let heads = match disk {
        d if d <= 528_482_304 => 16,
        d if d <= 1_056_964_608 => 32,
        d if d <= 2_113_929_216 => 64,
        d if d > 4_227_858_432 => 255,
        _ => 128,
    };
    // The partition table rebuilds geometry from the disk length, so cylinders are not capped.
    let cylinders = disk / (63 * heads * 512);
    let sector_count = 63 * (cylinders * heads - 1);
    let sectors_per_cluster = match sector_count {
        s if s <= 532_480 => 1,
        s if s <= 16_777_216 => 8,
        s if s <= 33_554_432 => 16,
        s if s > 67_108_864 => 64,
        _ => 32,
    };
    // DiscUtils' CalcFatSize: one 32-bit entry per cluster, rounded up to whole sectors.
    let entries = (sector_count / sectors_per_cluster).unsigned_abs();
    let fat_size_sectors = i64::try_from((entries * 32 / 8).div_ceil(512)).ok()?;
    let data_sectors = sector_count - 32 - 2 * fat_size_sectors;
    Some(Fat32Layout {
        heads,
        cylinders,
        sector_count,
        sectors_per_cluster,
        cluster_size: sectors_per_cluster * 512,
        fat_size_sectors,
        data_sectors,
        total_data_clusters: data_sectors / sectors_per_cluster,
    })
}

/// `DiskFormatter.EraseSignatures`: zero the first and last MiB, removing the MBR, both GPT areas
/// and filesystem signatures (DiscUtils rewrites only sector 0).
pub fn erase_signatures<T: Write + Seek>(disk: &mut T, size: u64) -> Result<()> {
    ensure!(
        is_supported_disk_size(size),
        "The selected disk is outside the supported 1 GiB to 1 TiB MBR/FAT32 size range."
    );
    const BLOCK: u64 = 1024 * 1024;
    let zeros = vec![0u8; BLOCK as usize];
    disk.seek(SeekFrom::Start(0))?;
    disk.write_all(&zeros[..BLOCK.min(size) as usize])?;
    if size > BLOCK {
        let tail = BLOCK.max(size - BLOCK);
        disk.seek(SeekFrom::Start(tail))?;
        disk.write_all(&zeros[..BLOCK.min(size - tail) as usize])?;
    }
    disk.flush()?;
    Ok(())
}

/// DiscUtils' `Geometry`: cylinders, heads per cylinder, sectors per track, bytes per sector.
#[derive(Clone, Copy)]
struct Geometry {
    cylinders: i64,
    heads: i64,
    sectors: i64,
    bytes_per_sector: i64,
}

impl Geometry {
    fn is_bios_safe(self) -> bool {
        self.cylinders <= 1024 && self.heads <= 255 && self.sectors <= 63
    }
    fn to_lba(self, cylinder: i64, head: i64, sector: i64) -> i64 {
        (cylinder * self.heads + head) * self.sectors + sector - 1
    }
    fn to_chs(self, lba: i64) -> (i64, i64, i64) {
        let per_cylinder = self.heads * self.sectors;
        let rest = lba % per_cylinder;
        (
            lba / per_cylinder,
            rest / self.sectors,
            rest % self.sectors + 1,
        )
    }
}

fn lba_assisted(capacity: i64, bytes_per_sector: i64) -> Geometry {
    let heads = match capacity {
        c if c <= 504 * ONE_MIB => 16,
        c if c <= 1008 * ONE_MIB => 32,
        c if c <= 2016 * ONE_MIB => 64,
        c if c <= 4032 * ONE_MIB => 128,
        _ => 255,
    };
    let cylinders = 1024.min(capacity / (63 * heads * bytes_per_sector));
    Geometry {
        cylinders,
        heads,
        sectors: 63,
        bytes_per_sector,
    }
}

fn from_capacity(capacity: i64) -> Geometry {
    let total = if capacity > 65535 * 16 * 255 * SECTOR {
        65535 * 16 * 255
    } else {
        capacity / SECTOR
    };
    let (sectors, heads) = if total > 65535 * 16 * 63 {
        (255, 16)
    } else {
        let mut sectors = 17;
        let mut product = total / sectors;
        let mut heads = ((product + 1023) / 1024).max(4);
        if product >= heads * 1024 || heads > 16 {
            sectors = 31;
            heads = 16;
            product = total / sectors;
        }
        if product >= heads * 1024 {
            sectors = 63;
            heads = 16;
        }
        (sectors, heads)
    };
    Geometry {
        cylinders: total / sectors / heads,
        heads,
        sectors,
        bytes_per_sector: SECTOR,
    }
}

/// `BiosPartitionTable.DetectGeometry`: from an existing MBR or GPT when there is one.
fn detect_geometry<T: Read + Seek>(
    disk: &mut T,
    capacity: i64,
    boot: &[u8; 512],
) -> Result<Geometry> {
    if boot[510] == 0x55 && boot[511] == 0xaa {
        let record = |index: usize| &boot[0x1be + index * 16..0x1be + index * 16 + 16];
        if record(0)[4] == 0xee && capacity >= MIN_GPT_DISK_SIZE {
            let mut head = vec![0u8; MIN_GPT_DISK_SIZE as usize];
            disk.seek(SeekFrom::Start(0))?;
            disk.read_exact(&mut head)?;
            let offset = head
                .windows(8)
                .position(|window| window == b"EFI PART")
                .map_or(-1, |at| at as i64);
            return Ok(lba_assisted(capacity, offset.max(SECTOR)));
        }
        let max_head = (0..4)
            .map(|index| i64::from(record(index)[5]))
            .max()
            .unwrap_or(0);
        let max_sector = (0..4)
            .map(|index| i64::from(record(index)[6] & 0x3f))
            .max()
            .unwrap_or(0);
        if max_head > 0 && max_sector > 0 {
            let cylinder_size = (max_head + 1) * max_sector * SECTOR;
            return Ok(Geometry {
                cylinders: (capacity + cylinder_size - 1) / cylinder_size,
                heads: max_head + 1,
                sectors: max_sector,
                bytes_per_sector: SECTOR,
            });
        }
    }
    Ok(from_capacity(capacity))
}

/// Volume serial from the clock, as `FatFileSystem.FormatPartition` derives it from UTC ticks.
fn volume_id() -> u32 {
    let ticks = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| (elapsed.as_nanos() / 100) as i64)
        + 621_355_968_000_000_000;
    ((ticks & 0xffff) | (ticks >> 32)) as u32
}

pub fn format_fat32<T: Read + Write + Seek>(disk: &mut T, size: u64) -> Result<()> {
    ensure!(
        is_supported_disk_size(size),
        "The selected disk is outside the supported 1 GiB to 1 TiB MBR/FAT32 size range."
    );
    let capacity = i64::try_from(size)?;
    let mut mbr = [0u8; 512];
    disk.seek(SeekFrom::Start(0))?;
    disk.read_exact(&mut mbr)?;
    let geometry = detect_geometry(disk, capacity, &mbr)?;
    let bios = if geometry.is_bios_safe() {
        geometry
    } else {
        lba_assisted(capacity, geometry.bytes_per_sector)
    };

    // One active partition over every whole cylinder; the boot code already on the disk stays.
    let cylinders = capacity / (bios.heads * bios.sectors * bios.bytes_per_sector);
    let first = bios.to_lba(0, 1, 1);
    let last = bios.to_lba(cylinders - 1, bios.heads - 1, bios.sectors);
    let span = (last - first) * bios.bytes_per_sector;
    let kind = if span < 512 * ONE_MIB {
        0x06
    } else if span < 1023 * 254 * 63 * 512 {
        0x0b
    } else {
        0x0c
    };
    let clamp = |(cylinder, head, sector): (i64, i64, i64)| {
        if cylinder > 1023 {
            (1023, 254, 63)
        } else {
            (cylinder, head, sector)
        }
    };
    let (start, end) = (clamp(bios.to_chs(first)), clamp(bios.to_chs(last)));
    let chs = |(cylinder, head, sector): (i64, i64, i64)| {
        [
            head as u8,
            ((sector & 0x3f) | ((cylinder >> 2) & 0xc0)) as u8,
            (cylinder & 0xff) as u8,
        ]
    };
    let count = last - first + 1;
    mbr[0x1be..0x1fe].fill(0);
    mbr[0x1be] = 0x80;
    mbr[0x1bf..0x1c2].copy_from_slice(&chs(start));
    mbr[0x1c2] = kind;
    mbr[0x1c3..0x1c6].copy_from_slice(&chs(end));
    mbr[0x1c6..0x1ca].copy_from_slice(&(first as u32).to_le_bytes());
    mbr[0x1ca..0x1ce].copy_from_slice(&(count as u32).to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xaa;
    disk.seek(SeekFrom::Start(0))?;
    disk.write_all(&mbr)?;

    // INFALLIBLE: partitions this size are FAT32 in DiscUtils; a smaller one would be FAT16,
    // which the reference app rejects right after formatting.
    if count < 1024 * 1024 {
        bail!("DiscUtils did not create the expected FAT32 boot sector.");
    }
    let base = (first * SECTOR) as u64;
    let per_cluster: u8 = match count {
        c if c <= 532_480 => 1,
        c if c <= 16_777_216 => 8,
        c if c <= 33_554_432 => 16,
        c if c <= 67_108_864 => 32,
        _ => 64,
    };
    let reserved: u16 = 32;
    let bytes_per_sector = geometry.bytes_per_sector;
    let fat_sectors =
        ((count / i64::from(per_cluster)) * 4 + bytes_per_sector - 1) / bytes_per_sector;
    let mut boot = [0u8; 512];
    boot[0..3].copy_from_slice(&[0xeb, 0x3c, 0x90]);
    boot[3..11].copy_from_slice(b"DISCUTIL");
    boot[11..13].copy_from_slice(&(bytes_per_sector as u16).to_le_bytes());
    boot[13] = per_cluster;
    boot[14..16].copy_from_slice(&reserved.to_le_bytes());
    boot[16] = 2;
    boot[21] = 0xf8;
    boot[24..26].copy_from_slice(&(geometry.sectors as u16).to_le_bytes());
    boot[26..28].copy_from_slice(&(geometry.heads as u16).to_le_bytes());
    boot[28..32].copy_from_slice(&(first as u32).to_le_bytes());
    boot[32..36].copy_from_slice(&(count as u32).to_le_bytes());
    boot[36..40].copy_from_slice(&(fat_sectors as u32).to_le_bytes());
    boot[44..48].copy_from_slice(&2u32.to_le_bytes());
    boot[48..50].copy_from_slice(&1u16.to_le_bytes());
    boot[50..52].copy_from_slice(&6u16.to_le_bytes());
    boot[64] = 0x80;
    boot[66] = 0x29;
    boot[67..71].copy_from_slice(&volume_id().to_le_bytes());
    boot[71..82].copy_from_slice(LABEL);
    boot[82..90].copy_from_slice(b"FAT32   ");
    boot[510] = 0x55;
    boot[511] = 0xaa;
    disk.seek(SeekFrom::Start(base))?;
    disk.write_all(&boot)?;

    // Both FAT copies, then the empty one-cluster root directory.
    let fat_bytes = (fat_sectors * bytes_per_sector) as u64;
    let mut head = [0u8; 12];
    for (entry, value) in [0x0fff_fff8u32, 0x0fff_ffff, 0x0fff_ffff]
        .iter()
        .enumerate()
    {
        head[entry * 4..entry * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    disk.seek(SeekFrom::Start(
        base + u64::from(reserved) * bytes_per_sector as u64,
    ))?;
    // Large writes: the helper opens the device with O_SYNC, so every write waits for the disk.
    let zeros = vec![0u8; 16 << 20];
    for _ in 0..2 {
        let written = head.len().min(fat_bytes as usize);
        disk.write_all(&head[..written])?;
        write_zeros(disk, fat_bytes - written as u64, &zeros)?;
    }
    write_zeros(
        disk,
        u64::from(per_cluster) * bytes_per_sector as u64,
        &zeros,
    )?;

    finalize_metadata(disk, base, count as u64 * 512)?;
    disk.flush()?;
    Ok(())
}

fn write_zeros<T: Write>(disk: &mut T, mut length: u64, zeros: &[u8]) -> Result<()> {
    while length > 0 {
        let chunk = length.min(zeros.len() as u64) as usize;
        disk.write_all(&zeros[..chunk])?;
        length -= chunk as u64;
    }
    Ok(())
}

/// The reference app's `FinalizeFat32Metadata`: the label and the backup boot sector and
/// FSInfo that DiscUtils declares but leaves empty.
fn finalize_metadata<T: Read + Write + Seek>(disk: &mut T, base: u64, length: u64) -> Result<()> {
    let mut boot = [0u8; 512];
    disk.seek(SeekFrom::Start(base))?;
    disk.read_exact(&mut boot)?;
    ensure!(
        &boot[82..90] == b"FAT32   ",
        "DiscUtils did not create the expected FAT32 boot sector."
    );
    ensure!(
        boot[510..] == [0x55, 0xaa],
        "The FAT32 formatter returned an invalid boot-sector signature."
    );
    let word = |offset: usize| u16::from_le_bytes([boot[offset], boot[offset + 1]]);
    let (sector_size, reserved, info, backup) = (word(11), word(14), word(48), word(50));
    ensure!(
        sector_size == 512,
        "The FAT32 formatter returned an invalid sector size."
    );
    ensure!(
        info != 0
            && info < reserved
            && backup != 0
            && backup < reserved
            && u32::from(backup) + u32::from(info) < u32::from(reserved),
        "The FAT32 formatter returned invalid backup metadata locations."
    );
    boot[66] = 0x29;
    boot[71..82].copy_from_slice(LABEL);
    for sector in [0, u64::from(backup)] {
        write_sector(disk, base, sector, &boot, length)?;
    }
    let mut fsinfo = [0u8; 512];
    fsinfo[0..4].copy_from_slice(&0x41615252u32.to_le_bytes());
    fsinfo[484..488].copy_from_slice(&0x61417272u32.to_le_bytes());
    fsinfo[488..492].copy_from_slice(&u32::MAX.to_le_bytes());
    fsinfo[492..496].copy_from_slice(&u32::MAX.to_le_bytes());
    fsinfo[508..512].copy_from_slice(&0xaa550000u32.to_le_bytes());
    for sector in [u64::from(info), u64::from(backup) + u64::from(info)] {
        write_sector(disk, base, sector, &fsinfo, length)?;
    }
    Ok(())
}

fn write_sector<T: Write + Seek>(
    disk: &mut T,
    base: u64,
    sector: u64,
    data: &[u8; 512],
    length: u64,
) -> Result<()> {
    let offset = sector
        .checked_mul(512)
        .ok_or_else(|| anyhow::anyhow!("FAT32 metadata offset overflow"))?;
    if offset.checked_add(512).is_none_or(|end| end > length) {
        bail!("The FAT32 metadata lies outside the partition.")
    }
    disk.seek(SeekFrom::Start(base + offset))?;
    disk.write_all(data)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn policy_matches_original() {
        assert!(!is_supported_disk_size(MINIMUM_DISK_SIZE - 1));
        assert!(is_supported_disk_size(MINIMUM_DISK_SIZE));
        assert!(is_supported_disk_size(MAXIMUM_DISK_SIZE));
        assert!(!is_supported_disk_size(MAXIMUM_DISK_SIZE + 1));
    }
    #[test]
    fn sparse_image_matches_discutils_layout_and_is_readable() -> Result<()> {
        let mut disk = tempfile::tempfile()?;
        disk.set_len(MINIMUM_DISK_SIZE)?;
        format_fat32(&mut disk, MINIMUM_DISK_SIZE)?;
        disk.seek(SeekFrom::Start(0))?;
        let mut mbr = [0; 512];
        disk.read_exact(&mut mbr)?;
        // Active FAT32 (CHS) partition from sector 63 over 520 cylinders of 64 heads.
        assert_eq!(hex(&mbr[446..462]), "800101000b3fbf073f000000c1fd1f00");
        assert!(mbr[462..510].iter().all(|b| *b == 0));
        let start = u32::from_le_bytes(mbr[454..458].try_into()?);
        let count = u32::from_le_bytes(mbr[458..462].try_into()?);
        let mut p = fscommon::StreamSlice::new(
            &mut disk,
            u64::from(start) * 512,
            u64::from(start + count) * 512,
        )?;
        let mut boot = [0; 512];
        p.read_exact(&mut boot)?;
        assert_eq!(&boot[3..11], b"DISCUTIL");
        assert_eq!((boot[13], boot[24], boot[26]), (8, 63, 16));
        assert_eq!(&boot[71..82], b"BADUPDATE  ");
        let mut other = [0; 512];
        p.seek(SeekFrom::Start(6 * 512))?;
        p.read_exact(&mut other)?;
        assert_eq!(boot, other);
        p.seek(SeekFrom::Start(0))?;
        let fs = fatfs::FileSystem::new(p, fatfs::FsOptions::new())?;
        assert_eq!(fs.fat_type(), fatfs::FatType::Fat32);
        {
            let root = fs.root_dir();
            root.create_file("ready.txt")?.write_all(b"installed")?;
            let mut result = String::new();
            root.open_file("ready.txt")?.read_to_string(&mut result)?;
            assert_eq!(result, "installed");
        }
        fs.unmount()?;
        Ok(())
    }
    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
}
