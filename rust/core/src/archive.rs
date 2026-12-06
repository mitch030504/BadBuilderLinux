//! Bounded archive inventory and extraction; no archive path reaches disk before validation.
//! Format detection, the entries accepted and the failure raised follow SharpCompress 0.50.4 as
//! the reference app's `ArchiveService` uses it.
use crate::models::Artifact;
use crate::paths::{
    normalize_relative_path, resolve_inside, validate_fat_relative_path, validate_identifier,
};
use crate::runtime::check_cancelled;
use anyhow::{Context, Result, ensure};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Debug, Clone, Copy)]
pub struct ExtractionLimits {
    pub max_entries: usize,
    pub max_expanded_bytes: u64,
    pub target_capacity_bytes: u64,
    pub staging_available_bytes: u64,
}
impl ExtractionLimits {
    pub fn create_default(staging: &Path, capacity: u64) -> Result<Self> {
        fs::create_dir_all(staging)?;
        let available = fs2::available_space(staging)?;
        Ok(Self {
            max_entries: 100_000,
            max_expanded_bytes: 16 * 1024 * 1024 * 1024,
            target_capacity_bytes: capacity,
            staging_available_bytes: available.saturating_sub(64 * 1024 * 1024),
        })
    }
    pub fn effective_byte_limit(&self) -> u64 {
        self.max_expanded_bytes
            .min(self.target_capacity_bytes)
            .min(self.staging_available_bytes)
    }
}
/// The exception the reference app raises for an archive failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// `InvalidDataException`: a path, size or count the app refuses.
    InvalidData,
    /// `IOException`.
    Io,
    /// `FileNotFoundException`.
    NotFound,
    /// SharpCompress `ArchiveOperationException`: no supported format, or an unreadable 7z or RAR layout.
    Operation,
    /// SharpCompress `ArchiveException`: no zip central directory.
    Archive,
    /// SharpCompress `IncompleteArchiveException`.
    Incomplete,
    /// SharpCompress `InvalidFormatException`: a CRC or size mismatch.
    InvalidFormat,
    /// SharpCompress `DataErrorException`: corrupt LZMA data.
    DataError,
    /// SharpCompress `ZlibException`: corrupt deflate data in a zip.
    Zlib,
}

impl FailureKind {
    /// SharpCompress's own exceptions, which the homebrew scan does not catch.
    pub fn is_library(self) -> bool {
        !matches!(self, Self::InvalidData | Self::Io | Self::NotFound)
    }
}

#[derive(Debug)]
pub struct ArchiveFailure {
    pub kind: FailureKind,
    message: String,
}

impl fmt::Display for ArchiveFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ArchiveFailure {}

fn failure(kind: FailureKind, message: impl fmt::Display) -> anyhow::Error {
    anyhow::Error::new(ArchiveFailure {
        kind,
        message: message.to_string(),
    })
}

fn classified(error: &(dyn std::error::Error + 'static)) -> Option<FailureKind> {
    if let Some(found) = error.downcast_ref::<ArchiveFailure>() {
        return Some(found.kind);
    }
    error
        .downcast_ref::<io::Error>()
        .and_then(io::Error::get_ref)
        .and_then(|inner| inner.downcast_ref::<ArchiveFailure>())
        .map(|found| found.kind)
}

/// What an error from this module stands for: checks are `InvalidData`, file system errors `Io`.
pub fn failure_kind(error: &anyhow::Error) -> FailureKind {
    if let Some(kind) = error.chain().find_map(classified) {
        return kind;
    }
    if error.chain().any(|cause| cause.is::<io::Error>()) {
        FailureKind::Io
    } else {
        FailureKind::InvalidData
    }
}

/// Tags a library error with the exception the reference raises at that point, unless it
/// carries a failure this module already classified (a check made inside a library callback).
fn tagged<E: Into<anyhow::Error>>(kind: FailureKind) -> impl FnOnce(E) -> anyhow::Error {
    move |error| {
        let error = error.into();
        if error.chain().find_map(classified).is_some() {
            error
        } else {
            failure(kind, format!("{error:#}"))
        }
    }
}

#[derive(Debug, Clone)]
struct Entry {
    /// The entry's position in the archive library's own list.
    index: usize,
    path: String,
    directory: bool,
    size: Option<u64>,
}
/// One archive entry as the reference iterates it: library index, name, directory, size, link.
type RawEntry = (usize, String, bool, Option<u64>, bool);
#[derive(Clone, Copy)]
enum Format {
    Zip,
    Seven,
    Rar,
    Tar,
    Single,
}
const RAR4: &[u8] = b"Rar!\x1a\x07\x00";
const RAR5: &[u8] = b"Rar!\x1a\x07\x01\x00";
const SEVEN: &[u8] = b"7z\xbc\xaf\x27\x1c";
const UNKNOWN: &str =
    "Cannot determine compressed stream type. Supported Archive Formats: Zip, Rar, Tar, GZip, 7Zip";

/// `ZipArchive.IsZipFile`: the first header is a complete zip record.
fn zip_header(bytes: &[u8]) -> bool {
    let word = |at: usize| {
        bytes
            .get(at..at + 2)
            .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
    };
    match bytes.get(..4) {
        Some(b"PK\x03\x04") => {
            matches!((word(26), word(28)), (Some(n), Some(e)) if bytes.len() >= 30 + n + e)
        }
        Some(b"PK\x01\x02") => matches!(
            (word(28), word(30), word(32)),
            (Some(n), Some(e), Some(c)) if bytes.len() >= 46 + n + e + c
        ),
        Some(b"PK\x05\x06") => word(20).is_some_and(|c| bytes.len() >= 22 + c),
        Some(b"PK\x06\x06" | b"PK\x06\x07") => true,
        Some(b"PK\x07\x08") => zip_header(&bytes[4..]),
        _ => false,
    }
}

/// `TarArchive.IsTarFile`: a complete first block whose checksum and numbers parse, or an
/// all-zero block, which SharpCompress reads as an empty archive.
fn tar_header(bytes: &[u8]) -> bool {
    let Some(block) = bytes.get(..512) else {
        return false;
    };
    if block.iter().all(|b| *b == 0) {
        return true;
    }
    // `Convert.ToInt64(text.TrimNulls(), 8)`: octal digits only, empty is zero.
    let octal = |at: usize, count: usize| -> Option<i64> {
        let text = std::str::from_utf8(&block[at..at + count]).ok()?;
        let text = text.trim_matches('\0');
        if text.is_empty() {
            return Some(0);
        }
        if !text.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return None;
        }
        i64::from_str_radix(text, 8).ok()
    };
    let field: i64 = block[148..156].iter().map(|b| i64::from(*b)).sum();
    let field_signed: i64 = block[148..156].iter().map(|b| i64::from(*b as i8)).sum();
    let unsigned = 256 + block.iter().map(|b| i64::from(*b)).sum::<i64>() - field;
    let signed = 256 + block.iter().map(|b| i64::from(*b as i8)).sum::<i64>() - field_signed;
    let Some(checksum) = octal(148, 7) else {
        return false;
    };
    if checksum != unsigned && checksum != signed {
        return false;
    }
    let kind = block[156];
    if matches!(kind, b'L' | b'K' | b'x' | b'g') {
        return true;
    }
    let binary = |at: usize| block[at] & 0x80 != 0;
    let size = if binary(124) { None } else { octal(124, 11) };
    if size.is_none() && !binary(124)
        || octal(100, 7).is_none()
        || (octal(108, 7).is_none() && !binary(108))
        || (octal(116, 7).is_none() && !binary(116))
        || octal(136, 11).is_none()
    {
        return false;
    }
    let trimmed = |range: std::ops::Range<usize>| block[range].iter().any(|b| *b != 0);
    let ustar = &block[257..262] == b"ustar";
    if trimmed(0..100) || (ustar && trimmed(345..502)) {
        return true;
    }
    size == Some(0)
        && matches!(
            kind,
            b'\0' | b'0'..=b'7' | b'K' | b'L' | b'S' | b'V' | b'g' | b'x'
        )
}

/// `ArchiveFactory.OpenArchive`: Zip, RAR, TAR, GZip and 7z are probed in that order.
fn format(path: &Path) -> Result<Format> {
    let mut file = File::open(path)?;
    let mut prefix = Vec::new();
    Read::by_ref(&mut file)
        .take(30 + 2 * 65_535)
        .read_to_end(&mut prefix)?;
    if zip_header(&prefix) {
        return Ok(Format::Zip);
    }
    if prefix.starts_with(RAR4) || prefix.starts_with(RAR5) {
        return Ok(Format::Rar);
    }
    if tar_header(&prefix) {
        return Ok(Format::Tar);
    }
    if prefix.len() >= 10 && prefix[..3] == [0x1f, 0x8b, 8] {
        // ArchiveFactory.OpenArchive deliberately excludes compressed TARs. Its
        // streaming ReaderFactory supports them, but the original app never uses it.
        let mut decoded = Vec::new();
        let _ = flate2::read::GzDecoder::new(File::open(path)?)
            .take(512)
            .read_to_end(&mut decoded);
        if !tar_header(&decoded) {
            return Ok(Format::Single);
        }
        return Err(failure(FailureKind::Operation, UNKNOWN));
    }
    if prefix.starts_with(SEVEN) {
        return Ok(Format::Seven);
    }
    Err(failure(FailureKind::Operation, UNKNOWN))
}

fn fold(path: &str) -> String {
    path.chars()
        .flat_map(|c| {
            if c == '\u{0131}' || c == '\u{017f}' {
                vec![c]
            } else {
                let u = c.to_uppercase().collect::<Vec<_>>();
                if u.len() == 1 { u } else { vec![c] }
            }
        })
        .collect()
}
fn parents(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').rev().map(|(i, _)| &path[..i])
}
/// `ArchiveService.InspectEntries`.
fn validate_entries(raw: Vec<RawEntry>, limits: ExtractionLimits) -> Result<Vec<Entry>> {
    let mut paths = HashSet::new();
    let mut files = HashSet::new();
    let mut total = 0u64;
    let mut entries = Vec::new();
    for (count, (index, name, directory, size, link)) in raw.into_iter().enumerate() {
        check_cancelled()?;
        ensure!(
            count < limits.max_entries,
            "The archive contains more than {} entries.",
            limits.max_entries
        );
        let path = normalize_relative_path(&name)?;
        if path == "." {
            continue;
        }
        validate_fat_relative_path(&path)?;
        ensure!(
            paths.insert(fold(&path)),
            "The archive contains duplicate or case-colliding paths: {path}"
        );
        ensure!(!link, "Archive links are not allowed: {path}");
        for parent in parents(&path) {
            ensure!(
                !files.contains(&fold(parent)),
                "An archive file collides with a parent directory: {parent}"
            );
        }
        if !directory {
            files.insert(fold(&path));
            if let Some(size) = size {
                total = total
                    .checked_add(size)
                    .context("Archive expanded size overflow.")?;
                ensure!(
                    total <= limits.effective_byte_limit(),
                    "The archive declares more expanded data than the configured or available capacity limit."
                );
            }
        }
        entries.push(Entry {
            index,
            path,
            directory,
            size,
        });
    }
    for path in &paths {
        for parent in parents(path) {
            ensure!(
                !files.contains(parent),
                "An archive file collides with a parent directory: {parent}"
            );
        }
    }
    Ok(entries)
}
fn tar_reader(path: &Path) -> Result<Box<dyn Read>> {
    Ok(Box::new(BufReader::new(File::open(path)?)))
}
fn gzip_info(path: &Path) -> Result<(String, u64)> {
    let decoder = flate2::read::GzDecoder::new(File::open(path)?);
    let name = decoder
        .header()
        .and_then(|h| h.filename())
        .context("The archive contains an entry without a path.")?;
    let name = String::from_utf8_lossy(name).into_owned();
    let mut file = File::open(path)?;
    file.seek(SeekFrom::End(-4))?;
    let mut size = [0; 4];
    file.read_exact(&mut size)?;
    Ok((name, u64::from(u32::from_le_bytes(size))))
}

/// The central directory's names in order, duplicates included: the zip crate keeps one entry
/// per name, while the reference iterates every record. `None` when it cannot be read here.
fn central_directory_names(path: &Path) -> Option<Vec<Vec<u8>>> {
    fn number(bytes: &[u8], at: usize, width: usize) -> Option<u64> {
        let field = bytes.get(at..at + width)?;
        Some(
            field
                .iter()
                .rev()
                .fold(0u64, |value, byte| (value << 8) | u64::from(*byte)),
        )
    }
    let mut file = File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let tail_length = length.min(22 + 65_535 + 20);
    file.seek(SeekFrom::Start(length - tail_length)).ok()?;
    let mut tail = vec![0; usize::try_from(tail_length).ok()?];
    file.read_exact(&mut tail).ok()?;
    let at = (0..=tail.len().checked_sub(22)?)
        .rev()
        .find(|&i| tail[i..i + 4] == *b"PK\x05\x06")?;
    let mut count = number(&tail, at + 10, 2)?;
    let mut size = number(&tail, at + 12, 4)?;
    let mut offset = number(&tail, at + 16, 4)?;
    if count == 0xffff || size == 0xffff_ffff || offset == 0xffff_ffff {
        let locator = tail.get(at.checked_sub(20)?..at)?;
        if locator[..4] != *b"PK\x06\x07" {
            return None;
        }
        file.seek(SeekFrom::Start(number(locator, 8, 8)?)).ok()?;
        let mut record = [0u8; 56];
        file.read_exact(&mut record).ok()?;
        if record[..4] != *b"PK\x06\x06" {
            return None;
        }
        count = number(&record, 32, 8)?;
        size = number(&record, 40, 8)?;
        offset = number(&record, 48, 8)?;
    }
    if size > 512 * 1024 * 1024 {
        return None;
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut directory = vec![0; usize::try_from(size).ok()?];
    file.read_exact(&mut directory).ok()?;
    let mut names = Vec::new();
    let mut position = 0usize;
    for _ in 0..count {
        let record = directory.get(position..position + 46)?;
        if record[..4] != *b"PK\x01\x02" {
            return None;
        }
        let name = usize::try_from(number(record, 28, 2)?).ok()?;
        let extra = usize::try_from(number(record, 30, 2)?).ok()?;
        let comment = usize::try_from(number(record, 32, 2)?).ok()?;
        names.push(directory.get(position + 46..position + 46 + name)?.to_vec());
        position += 46 + name + extra + comment;
    }
    Some(names)
}

/// The zip crate's entry index for every central directory record, in record order.
fn zip_order(path: &Path, len: usize) -> Vec<usize> {
    let Some(names) = central_directory_names(path) else {
        return (0..len).collect();
    };
    let mut first: HashMap<Vec<u8>, usize> = HashMap::new();
    let order: Vec<usize> = names
        .into_iter()
        .map(|name| {
            let next = first.len();
            *first.entry(name).or_insert(next)
        })
        .collect();
    if first.len() == len {
        order
    } else {
        (0..len).collect()
    }
}

fn rar_options(limits: ExtractionLimits) -> rars::ArchiveReadOptions<'static> {
    rars::ArchiveReadOptions::new()
        .with_max_header_count(limits.max_entries as u64 + 64)
        .with_max_header_bytes(64 * 1024 * 1024)
        .with_max_reader_workspace_bytes(512 * 1024 * 1024)
        .with_max_member_output_bytes(limits.effective_byte_limit())
        .with_max_total_output_bytes(limits.effective_byte_limit())
        .with_strict_member_sizes(true)
}
/// A RAR signature with nothing after it: SharpCompress finds no entries.
fn rar_signature_only(path: &Path) -> Result<bool> {
    if fs::metadata(path)?.len() > RAR5.len() as u64 {
        return Ok(false);
    }
    let bytes = fs::read(path)?;
    Ok(bytes == RAR4 || bytes == RAR5)
}
fn seven_reader(path: &Path) -> Result<sevenz_rust2::ArchiveReader<File>> {
    let short = fs::metadata(path)?.len() < 32;
    sevenz_rust2::ArchiveReader::new_with_memory_limit(
        File::open(path)?,
        sevenz_rust2::Password::empty(),
        512 * 1024,
    )
    .map_err(tagged(if short {
        FailureKind::Incomplete
    } else {
        FailureKind::Operation
    }))
}
fn inventory(path: &Path, kind: Format, limits: ExtractionLimits) -> Result<Vec<Entry>> {
    let mut raw: Vec<RawEntry> = Vec::new();
    match kind {
        Format::Zip => {
            let archive = zip::ZipArchive::new(BufReader::new(File::open(path)?))
                .map_err(tagged(FailureKind::Archive))?;
            for index in zip_order(path, archive.len()) {
                let e = archive
                    .by_index_data(index)
                    .map_err(tagged(FailureKind::Archive))?;
                // SharpCompress gives zip entries no link target: a symlink is a file.
                raw.push((
                    index,
                    e.name()?.into_owned(),
                    e.is_dir(),
                    Some(e.size()),
                    false,
                ));
                if raw.len() > limits.max_entries {
                    break;
                }
            }
        }
        Format::Seven => {
            let archive = seven_reader(path)?;
            for (index, e) in archive.archive().files.iter().enumerate() {
                // SharpCompress gives 7z entries no link target.
                raw.push((index, e.name.clone(), e.is_directory, Some(e.size), false));
                if raw.len() > limits.max_entries {
                    break;
                }
            }
        }
        Format::Rar if rar_signature_only(path)? => {}
        Format::Rar => {
            let archive = rars::ArchiveReader::read_path_with_options(path, rar_options(limits))
                .map_err(|error| {
                    let kind = rar_failure(&error);
                    tagged(kind)(error)
                })?;
            if archive.truncation().is_some() {
                return Err(failure(
                    FailureKind::Operation,
                    "The RAR archive is truncated.",
                ));
            }
            let encoding = archive.detect_legacy_name_encoding();
            for (index, member) in archive.members().enumerate() {
                let name = String::from_utf8(member.decoded_name(encoding)?.into_owned())
                    .context("The RAR archive has an invalid filename encoding.")?;
                // SharpCompress gives RAR entries no link target: a redirection is a file.
                raw.push((
                    index,
                    name,
                    member.meta.is_directory,
                    Some(member.meta.unpacked_size),
                    false,
                ));
                if raw.len() > limits.max_entries {
                    break;
                }
            }
        }
        Format::Tar => {
            let mut archive = tar::Archive::new(tar_reader(path)?);
            for (index, item) in archive
                .entries()
                .map_err(tagged(FailureKind::Incomplete))?
                .enumerate()
            {
                check_cancelled()?;
                let e = item.map_err(tagged(FailureKind::Incomplete))?;
                let kind = e.header().entry_type();
                raw.push((
                    index,
                    e.path()?
                        .to_str()
                        .context("Archive path is not valid Unicode.")?
                        .to_owned(),
                    kind.is_dir(),
                    Some(e.size()),
                    kind.is_symlink() || kind.is_hard_link(),
                ));
                if raw.len() > limits.max_entries {
                    break;
                }
            }
        }
        Format::Single => {
            let (name, size) = gzip_info(path)?;
            raw.push((0, name, false, Some(size), false));
        }
    }
    validate_entries(raw, limits)
}
/// The reference's `BoundedWriteStream`: the capacity left in the whole extraction while
/// writing, and the entry's declared size once it is written.
struct BoundedWriter {
    file: File,
    total: Rc<Cell<u64>>,
    written: u64,
    maximum: u64,
    expected: Option<u64>,
}
impl Write for BoundedWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        check_cancelled().map_err(io::Error::other)?;
        let total = self
            .total
            .get()
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| io::Error::other("Archive expanded size overflow."))?;
        if total > self.maximum {
            return Err(io::Error::other(ArchiveFailure {
                kind: FailureKind::InvalidData,
                message: "The archive expanded beyond the configured or available capacity limit."
                    .into(),
            }));
        }
        let n = self.file.write(bytes)?;
        self.total.set(self.total.get() + n as u64);
        self.written += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.expected.is_some_and(|n| n != self.written) {
            return Err(io::Error::other(ArchiveFailure {
                kind: FailureKind::InvalidData,
                message: "The expanded size does not match archive metadata.".into(),
            }));
        }
        self.file.flush()
    }
}
fn writer(
    root: &Path,
    entry: &Entry,
    total: &Rc<Cell<u64>>,
    maximum: u64,
) -> Result<BoundedWriter> {
    let destination = resolve_inside(root, &entry.path)?;
    fs::create_dir_all(
        destination
            .parent()
            .context("Archive destination has no parent.")?,
    )?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    Ok(BoundedWriter {
        file,
        total: Rc::clone(total),
        written: 0,
        maximum,
        expected: entry.size,
    })
}
/// Copies one entry; a read error is the library's, tagged with what the reference raises.
fn copy(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    read_failure: impl Fn(&io::Error) -> FailureKind,
) -> Result<()> {
    let mut buffer = [0; 81920];
    loop {
        check_cancelled()?;
        let count = reader.read(&mut buffer).map_err(|error| {
            let kind = read_failure(&error);
            tagged(kind)(error)
        })?;
        if count == 0 {
            break;
        }
        writer.write_all(&buffer[..count])?;
    }
    writer.flush()?;
    Ok(())
}
/// A zip read fails on the CRC (`InvalidFormatException`) or in the deflate stream (`ZlibException`).
fn zip_read_failure(deflated: bool) -> impl Fn(&io::Error) -> FailureKind {
    move |error| {
        if error.to_string() == "Invalid checksum" || !deflated {
            FailureKind::InvalidFormat
        } else {
            FailureKind::Zlib
        }
    }
}
/// A 7z read fails on the CRC (`InvalidFormatException`) or in the LZMA data (`DataErrorException`).
fn seven_failure(error: &(dyn std::error::Error + 'static)) -> FailureKind {
    let mut cause = Some(error);
    while let Some(current) = cause {
        let checksum = current
            .downcast_ref::<sevenz_rust2::Error>()
            .is_some_and(|e| matches!(e, sevenz_rust2::Error::ChecksumVerificationFailed))
            || current
                .downcast_ref::<io::Error>()
                .and_then(io::Error::get_ref)
                .and_then(|inner| inner.downcast_ref::<sevenz_rust2::Error>())
                .is_some_and(|e| matches!(e, sevenz_rust2::Error::ChecksumVerificationFailed));
        if checksum {
            return FailureKind::InvalidFormat;
        }
        cause = current.source();
    }
    FailureKind::DataError
}
/// A RAR fails on a CRC (`InvalidFormatException`) or reading past its end (`ArchiveOperationException`).
fn rar_failure(error: &rars::Error) -> FailureKind {
    if matches!(error.kind(), rars::ErrorKind::ChecksumMismatch) {
        FailureKind::InvalidFormat
    } else {
        FailureKind::Operation
    }
}
/// Writes the entries a library's extraction never handed out (7z and RAR leave out empty
/// files), so they get the same check as the others.
fn write_unvisited(
    root: &Path,
    entries: &[Entry],
    visited: &HashSet<usize>,
    total: &Rc<Cell<u64>>,
    maximum: u64,
) -> Result<()> {
    for entry in entries
        .iter()
        .filter(|e| !e.directory && !visited.contains(&e.index))
    {
        writer(root, entry, total, maximum)?.flush()?;
    }
    Ok(())
}
pub fn extract(id: &str, path: &Path, staging: &Path, limits: ExtractionLimits) -> Result<PathBuf> {
    if !path.is_file() {
        return Err(failure(
            FailureKind::NotFound,
            format!("Staged file not found: {}", path.display()),
        ));
    }
    let root = resolve_inside(staging, &validate_identifier(id)?)?;
    if root.exists() {
        return Err(failure(
            FailureKind::Io,
            format!("The run-specific staging directory already exists for {id}."),
        ));
    }
    fs::create_dir_all(&root)?;
    let result = (|| {
        let kind = format(path)?;
        let entries = inventory(path, kind, limits)?;
        let total = Rc::new(Cell::new(0));
        let maximum = limits.effective_byte_limit();
        for e in entries.iter().filter(|e| e.directory) {
            fs::create_dir_all(resolve_inside(&root, &e.path)?)?;
        }
        match kind {
            Format::Zip => {
                let mut archive = zip::ZipArchive::new(BufReader::new(File::open(path)?))
                    .map_err(tagged(FailureKind::Archive))?;
                for e in entries.iter().filter(|e| !e.directory) {
                    let mut source = archive
                        .by_index(e.index)
                        .map_err(tagged(FailureKind::Archive))?;
                    let deflated = matches!(
                        source.compression(),
                        zip::CompressionMethod::Deflated | zip::CompressionMethod::Deflate64
                    );
                    let mut out = writer(&root, e, &total, maximum)?;
                    copy(&mut source, &mut out, zip_read_failure(deflated))?;
                }
            }
            Format::Seven => {
                let mut archive = seven_reader(path)?;
                let names: Vec<String> = archive
                    .archive()
                    .files
                    .iter()
                    .map(|f| f.name.clone())
                    .collect();
                let by_name: HashMap<&str, &Entry> = entries
                    .iter()
                    .map(|e| (names[e.index].as_str(), e))
                    .collect();
                let visited = RefCell::new(HashSet::new());
                let stash: RefCell<Option<anyhow::Error>> = RefCell::new(None);
                let decoded = archive.for_each_entries(|item, source| {
                    let Some(e) = by_name.get(item.name()) else {
                        return Ok(true);
                    };
                    if !e.directory {
                        visited.borrow_mut().insert(e.index);
                        let result = writer(&root, e, &total, maximum).and_then(|mut out| {
                            copy(source, &mut out, |error| seven_failure(error))
                        });
                        if let Err(error) = result {
                            stash.replace(Some(error));
                            return Err(sevenz_rust2::Error::Other("stopped".into()));
                        }
                    }
                    Ok(true)
                });
                if let Some(error) = stash.take() {
                    return Err(error);
                }
                if let Err(error) = decoded {
                    let kind = seven_failure(&error);
                    return Err(tagged(kind)(error));
                }
                write_unvisited(&root, &entries, &visited.borrow(), &total, maximum)?;
            }
            Format::Rar if entries.is_empty() => {}
            Format::Rar => {
                let archive =
                    rars::ArchiveReader::read_path_with_options(path, rar_options(limits))
                        .map_err(|error| {
                            let kind = rar_failure(&error);
                            tagged(kind)(error)
                        })?;
                let members = archive.members().collect::<Vec<_>>();
                let mut by_raw = HashMap::new();
                for entry in &entries {
                    let member = members.get(entry.index).context("RAR inventory changed.")?;
                    by_raw.insert(member.meta.name.clone(), entry);
                }
                let visited = RefCell::new(HashSet::new());
                let stash: RefCell<Option<anyhow::Error>> = RefCell::new(None);
                let extracted = archive.extract_to_with_options(rar_options(limits), |meta| {
                    let result = (|| -> Result<Box<dyn Write>> {
                        check_cancelled()?;
                        let entry = by_raw
                            .get(&meta.name)
                            .context("RAR extraction returned an unexpected entry.")?;
                        if entry.directory {
                            Ok(Box::new(io::sink()))
                        } else {
                            visited.borrow_mut().insert(entry.index);
                            Ok(Box::new(writer(&root, entry, &total, maximum)?))
                        }
                    })();
                    result.map_err(|error| {
                        let message = error.to_string();
                        stash.replace(Some(error));
                        rars::Error::from(io::Error::other(message))
                    })
                });
                if let Some(error) = stash.take() {
                    return Err(error);
                }
                if let Err(error) = extracted {
                    let kind = rar_failure(&error);
                    return Err(tagged(kind)(error));
                }
                write_unvisited(&root, &entries, &visited.borrow(), &total, maximum)?;
            }
            Format::Tar => {
                let mut archive = tar::Archive::new(tar_reader(path)?);
                let by_index: HashMap<_, _> = entries.iter().map(|e| (e.index, e)).collect();
                for (index, item) in archive
                    .entries()
                    .map_err(tagged(FailureKind::Incomplete))?
                    .enumerate()
                {
                    let mut item = item.map_err(tagged(FailureKind::Incomplete))?;
                    if let Some(entry) = by_index.get(&index)
                        && !entry.directory
                    {
                        let mut out = writer(&root, entry, &total, maximum)?;
                        copy(&mut item, &mut out, |_| FailureKind::Incomplete)?;
                    }
                }
            }
            Format::Single => {
                let e = entries.first().context("Compressed file has no entry.")?;
                let mut input = flate2::read::GzDecoder::new(File::open(path)?);
                let mut out = writer(&root, e, &total, maximum)?;
                copy(&mut input, &mut out, |_| FailureKind::InvalidFormat)?;
            }
        }
        Ok(root.clone())
    })();
    if result.is_err() {
        fs::remove_dir_all(&root)
            .with_context(|| format!("Could not clean failed extraction at {}", root.display()))?;
    }
    result
}
pub fn validate_layout(artifact: &Artifact, staging: &Path) -> Result<()> {
    if let Some(layout) = &artifact.layout {
        for required in &layout.required_paths {
            ensure!(
                resolve_inside(staging, required)?.exists(),
                "{} is missing required archive path '{required}'.",
                artifact.name
            );
        }
        if layout.single_top_level {
            let mut directories = 0;
            let mut files = 0;
            for entry in fs::read_dir(staging)? {
                let path = entry?.path();
                if path.is_dir() {
                    directories += 1;
                } else if path.is_file() {
                    files += 1;
                }
            }
            ensure!(
                directories == 1 && files == 0,
                "{} must contain exactly one top-level directory and no top-level files.",
                artifact.name
            );
        }
    }
    Ok(())
}
pub fn find_entry_points(path: &Path, root_only: bool) -> Result<Vec<String>> {
    let limits = ExtractionLimits {
        max_entries: 100_000,
        max_expanded_bytes: 16 * 1024 * 1024 * 1024,
        target_capacity_bytes: u64::MAX,
        staging_available_bytes: u64::MAX,
    };
    let mut paths = inventory(path, format(path)?, limits)?
        .into_iter()
        .filter(|e| !e.directory)
        .map(|e| e.path)
        .filter(|p| p.to_ascii_lowercase().ends_with(".xex") && (!root_only || !p.contains('/')))
        .collect::<Vec<_>>();
    paths.sort_by_key(|p| fold(p));
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn limits() -> ExtractionLimits {
        ExtractionLimits {
            max_entries: 100,
            max_expanded_bytes: 1024 * 1024,
            target_capacity_bytes: 1024 * 1024,
            staging_available_bytes: 1024 * 1024,
        }
    }
    fn zip(path: &Path, files: &[(&str, &str)]) -> Result<()> {
        let mut writer = zip::ZipWriter::new(File::create(path)?);
        for (name, data) in files {
            writer.start_file(
                *name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )?;
            writer.write_all(data.as_bytes())?;
        }
        writer.finish()?;
        Ok(())
    }
    #[test]
    fn rejects_traversal_collisions_and_limits_and_cleans() -> Result<()> {
        for files in [
            vec![("../escape", "x")],
            vec![("Apps/Test.xex", "a"), ("apps/test.xex", "b")],
            vec![("item/child.bin", "a"), ("item", "b")],
        ] {
            let t = tempfile::tempdir()?;
            let archive = t.path().join("fixture.zip");
            zip(&archive, &files)?;
            let staging = t.path().join("staging");
            fs::create_dir(&staging)?;
            assert!(extract("artifact", &archive, &staging, limits()).is_err());
            assert!(!staging.join("artifact").exists());
            assert!(!t.path().join("escape").exists());
        }
        let t = tempfile::tempdir()?;
        let archive = t.path().join("fixture.zip");
        zip(&archive, &[("large.bin", "too large")])?;
        let mut l = limits();
        l.max_expanded_bytes = 2;
        assert!(extract("artifact", &archive, t.path(), l).is_err());
        Ok(())
    }
    #[test]
    fn zip_crc_failure_cleans_and_valid_archive_lists_entries() -> Result<()> {
        let t = tempfile::tempdir()?;
        let path = t.path().join("valid.zip");
        zip(
            &path,
            &[
                ("payload/default.xex", "UNIQUE-CRC-PAYLOAD"),
                ("root.XEX", "x"),
            ],
        )?;
        assert_eq!(
            find_entry_points(&path, false)?,
            vec!["payload/default.xex", "root.XEX"]
        );
        assert_eq!(find_entry_points(&path, true)?, vec!["root.XEX"]);
        let extracted = extract("good", &path, t.path(), limits())?;
        assert_eq!(fs::read_to_string(extracted.join("root.XEX"))?, "x");
        let mut bytes = fs::read(&path)?;
        let offset = bytes
            .windows(18)
            .position(|v| v == b"UNIQUE-CRC-PAYLOAD")
            .context("Payload missing.")?;
        bytes[offset] ^= 0x40;
        fs::write(&path, bytes)?;
        assert!(extract("bad", &path, t.path(), limits()).is_err());
        assert!(!t.path().join("bad").exists());
        Ok(())
    }
    #[test]
    fn rejects_symlink_metadata_and_bounded_actual_output() -> Result<()> {
        assert!(
            validate_entries(vec![(0, "link".into(), false, Some(0), true)], limits()).is_err()
        );
        let t = tempfile::tempdir()?;
        let total = Rc::new(Cell::new(0));
        let e = Entry {
            index: 0,
            path: "file".into(),
            directory: false,
            size: Some(3),
        };
        let mut out = writer(t.path(), &e, &total, 3)?;
        assert!(out.write_all(b"four").is_err());
        assert_eq!(total.get(), 0);
        Ok(())
    }
    #[test]
    fn seven_zip_streaming_extracts_and_bounds_metadata() -> Result<()> {
        let t = tempfile::tempdir()?;
        let source = t.path().join("source.bin");
        fs::write(&source, "payload")?;
        let path = t.path().join("archive.7z");
        let mut archive = sevenz_rust2::ArchiveWriter::new(File::create(&path)?)?;
        archive.push_archive_entry(
            sevenz_rust2::ArchiveEntry::from_path(&source, "payload/default.xex".into()),
            Some(File::open(&source)?),
        )?;
        archive.finish()?;
        assert_eq!(
            find_entry_points(&path, false)?,
            vec!["payload/default.xex"]
        );
        let output = extract("seven", &path, t.path(), limits())?;
        assert_eq!(
            fs::read_to_string(output.join("payload/default.xex"))?,
            "payload"
        );
        let mut small = limits();
        small.max_expanded_bytes = 2;
        assert!(extract("small", &path, t.path(), small).is_err());
        Ok(())
    }
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320u32 & (0u32.wrapping_sub(crc & 1)));
            }
        }
        !crc
    }
    fn rar_header(mut bytes: Vec<u8>) -> Vec<u8> {
        let crc = crc32(&bytes[2..]) as u16;
        bytes[..2].copy_from_slice(&crc.to_le_bytes());
        bytes
    }
    #[test]
    fn rar4_streams_stored_member_and_checks_crc() -> Result<()> {
        let t = tempfile::tempdir()?;
        let path = t.path().join("fixture.rar");
        let name = b"default.xex";
        let payload = b"installed";
        let mut bytes = b"Rar!\x1a\x07\x00".to_vec();
        bytes.extend(rar_header(vec![0, 0, 0x73, 0, 0, 13, 0, 0, 0, 0, 0, 0, 0]));
        let mut header = vec![0, 0, 0x74, 0, 0x80];
        header.extend(((32 + name.len()) as u16).to_le_bytes());
        header.extend((payload.len() as u32).to_le_bytes());
        header.extend((payload.len() as u32).to_le_bytes());
        header.push(2);
        header.extend(crc32(payload).to_le_bytes());
        header.extend(0u32.to_le_bytes());
        header.extend([20, 0x30]);
        header.extend((name.len() as u16).to_le_bytes());
        header.extend(0x20u32.to_le_bytes());
        header.extend(name);
        bytes.extend(rar_header(header));
        bytes.extend(payload);
        bytes.extend(rar_header(vec![0, 0, 0x7b, 0, 0, 7, 0]));
        fs::write(&path, &bytes)?;
        assert_eq!(find_entry_points(&path, false)?, vec!["default.xex"]);
        let output = extract("rar", &path, t.path(), limits())?;
        assert_eq!(fs::read(output.join("default.xex"))?, payload);
        let offset = bytes
            .windows(payload.len())
            .position(|v| v == payload)
            .context("RAR fixture payload missing.")?;
        bytes[offset] ^= 0x40;
        fs::write(&path, bytes)?;
        assert!(extract("corrupt-rar", &path, t.path(), limits()).is_err());
        assert!(!t.path().join("corrupt-rar").exists());
        Ok(())
    }
    #[test]
    fn renamed_tar_streams_and_rejects_links() -> Result<()> {
        let t = tempfile::tempdir()?;
        let path = t.path().join("renamed.bin");
        let mut archive = tar::Builder::new(File::create(&path)?);
        let mut header = tar::Header::new_gnu();
        header.set_size(7);
        header.set_mode(0o644);
        header.set_cksum();
        archive.append_data(&mut header, "Apps/default.xex", &b"payload"[..])?;
        archive.finish()?;
        let output = extract("tar", &path, t.path(), limits())?;
        assert_eq!(
            fs::read_to_string(output.join("Apps/default.xex"))?,
            "payload"
        );
        let path = t.path().join("links.tar");
        let mut archive = tar::Builder::new(File::create(&path)?);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_link_name("elsewhere")?;
        header.set_cksum();
        archive.append_data(&mut header, "link", io::empty())?;
        archive.finish()?;
        assert!(extract("links", &path, t.path(), limits()).is_err());
        assert!(!t.path().join("links").exists());
        Ok(())
    }
    #[test]
    fn renamed_gzip_uses_header_name_and_rejects_missing_name_and_compressed_tar() -> Result<()> {
        let t = tempfile::tempdir()?;
        let path = t.path().join("renamed.bin");
        let mut gzip = flate2::GzBuilder::new()
            .filename("Apps/default.xex")
            .write(File::create(&path)?, flate2::Compression::default());
        gzip.write_all(b"payload")?;
        gzip.finish()?;
        assert_eq!(find_entry_points(&path, false)?, vec!["Apps/default.xex"]);
        let output = extract("gzip", &path, t.path(), limits())?;
        assert_eq!(fs::read(output.join("Apps/default.xex"))?, b"payload");
        let path = t.path().join("missing.gz");
        let mut gzip =
            flate2::write::GzEncoder::new(File::create(&path)?, flate2::Compression::default());
        gzip.write_all(b"payload")?;
        gzip.finish()?;
        assert!(extract("missing", &path, t.path(), limits()).is_err());
        let path = t.path().join("compressed.tar.gz");
        let gzip =
            flate2::write::GzEncoder::new(File::create(&path)?, flate2::Compression::default());
        let mut archive = tar::Builder::new(gzip);
        let mut header = tar::Header::new_gnu();
        header.set_size(7);
        header.set_mode(0o644);
        header.set_cksum();
        archive.append_data(&mut header, "default.xex", &b"payload"[..])?;
        archive.into_inner()?.finish()?;
        assert!(extract("compressed", &path, t.path(), limits()).is_err());
        Ok(())
    }
}
