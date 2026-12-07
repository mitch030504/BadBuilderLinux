# Rust port vs C# original: speed and real-USB behavior

Measured 2026-12-06 on one machine: 32-thread Intel CPU, 46 GB RAM, NVMe with btrfs, Linux
7.4 (CachyOS), .NET SDK 10.0.114, rustc 1.100.1. Medians of 5 runs after a discarded warm-up;
C# and Rust runs alternated. Memory is the peak RSS of the measured process.

## Method

- **End to end:** the shipped binaries: the C# self-contained single-file `linux-x64` publish
  (78.4 MB) and the Rust release binary (7.1 MB).
- **Operations:** two small drivers call the real functions once per process, as the app does:
  `ArchiveService`, `DiskFormatter`, `InstallService`, `FileServices.ComputeSHA256` and
  `DownloadService.DownloadToPartialAsync` on the C# side; the matching `badbuilder-core` functions
  on the Rust side. Times are measured inside the process, so .NET start-up is excluded there.
- **Data:** generated deterministically: a 184 MB tree of 2001 files (half incompressible, half
  text-like), packed as zip (deflate), 7z (LZMA2, solid), tar, stored RAR 5, and a 200 MB
  single-file gzip; a 1 GiB file for hashing; 512 MiB served by a local `python -m http.server`
  (`curl` fetches it in 0.50 s, so the server is not the limit).
- **Formatting:** sparse images opened as the Linux helper opens the USB device (write-through,
  flushed at the end).

## Results

| Operation | C# original | Rust | Speed-up |
|---|---|---|---|
| Start-up (`--version`) | 19.1 ms, 27.7 MB | 0.6 ms, 3.8 MB | 30x |
| Time to first menu (pseudo-terminal) | 191 ms, 50 MB | 1.1 ms, 4.8 MB | 175x |
| Extract zip, 184 MB / 2001 files | 1.36 s, 67 MB | 0.24 s, 3.9 MB | 5.7x |
| Extract tar | 0.31 s, 59 MB | 0.22 s, 3.2 MB | 1.4x |
| Extract gzip, 200 MB | 1.37 s, 45 MB | 0.24 s, 3.2 MB | 5.6x |
| Extract RAR 5 (stored) | 1.10 s, 61 MB | 0.22 s, 5.2 MB | 5.1x |
| Extract 7z solid, 50 / 200 / 500 files | 39 s / 309 s / 849 s | 0.67 s / 1.63 s / 1.66 s | 59x / 190x / 512x |
| Extract 7z non-solid, 500 files | 2.49 s | 1.52 s | 1.6x |
| Entry-point scan zip / 7z / tar / RAR | 164 / 152 / 147 / 147 ms | 8 / 10 / 49 / 9 ms | 21x / 16x / 3x / 16x |
| Install copy, 184 MB / 2001 files | 0.70 s, 56 MB | 0.74 s, 4.0 MB | 1.0x (disk-bound) |
| SHA-256 of 1 GiB | 0.88 s, 41 MB | 0.72 s, 2.7 MB | 1.2x |
| FAT32 format, 32 GiB image | 0.19 s, 51 MB | 0.08 s, 2.7 MB | 2.5x |
| FAT32 format, 1 TiB image | 0.46 s, 168 MB | 0.36 s, 2.7 MB | 1.3x |
| Download 512 MiB over local HTTP | 47.3 s, 49 MB | 0.75 s, 3.9 MB | 63x |

rust-anything's own `bench` over the 1594 recorded adapter cases (tiny calls, bridge included):
1.1x faster overall.

Why the large gaps:

- **Solid 7z:** the original extracts entry by entry from a random-access `IArchive`; for a solid
  archive SharpCompress decodes the shared block again from its start for every entry, so time
  grows with the square of the file count. The Rust port streams each block once.
- **Download:** the original opens the partial file with `FileOptions.WriteThrough`, so every
  80 KB write waits for the disk (about 11 MB/s here, whatever the network). The Rust port syncs
  once at the end, which is as durable once the download completes.
- **Start-up:** .NET runtime start and JIT versus a native binary.

## Real USB (SanDisk Cruzer Blade 29.3 GiB, /dev/sdb)

`device_test` ran each implementation's own root helper exactly as the app does: prepare (wipe,
FAT32 format, mount), install a 60.7 MB payload of 668 files as the desktop user, finalize (sync,
unmount); two rounds, alternating, with the stick's first MiB restored before each run.

- **Same result:** MBR entry, boot sector and backup, FSInfo and backup and FAT head are byte-identical
  apart from the clock-based volume serial (start sector 63, 32 sectors per cluster, 14975 FAT
  sectors, `DISCUTIL`/`BADUPDATE`); all 668 files read back hash-identical; same folders, free space
  and cluster count; identical `fsck.fat -n` output (only the DiscUtils quirk "label in boot sector but
  no volume label in root directory").
- **Time:** C# 25.5 s and 16.0 s, Rust 14.0 s and 20.0 s per run: bound by the stick, no meaningful
  difference.

## Found and fixed in the Rust port by these runs

- **Prepare failed on real hardware** (both rounds): `blockdev --rereadpt` returned "Device or
  resource busy" because udevd re-probed the disk the moment the formatter closed it. The helper now
  holds an exclusive BSD lock (what .NET's `FileShare.None` takes) from formatting until the kernel has
  re-read the table, per https://systemd.io/BLOCK_DEVICE_LOCKING/. The original releases its lock
  before the re-read and can hit the same race; it did not in these runs.
- **Formatting 1 TiB was 5x slower** than the original: 1 MiB synchronous writes; now 16 MiB.
- **RAR used 178 MB** for a 185 MB archive: a signature check read the whole file; now 5 MB.

No output changed: the 1594 recorded cases still match.

## Problems in the original, left as they are

- Quadratic solid-7z extraction and the write-through download (above).
- `dotnet publish -r linux-x64 --self-contained` fails with SDK 10.0.114: IL3000 for
  `Assembly.Location` in `LinuxDiskBackend.cs:146`, an error under `TreatWarningsAsErrors`. The
  benchmark build used `-p:WarningsNotAsErrors=IL3000`; the CI publish step may fail the same way.

## Real USB, C# v2.5.0 against Rust v3.0.0 (2026-12-07)

Same SanDisk Cruzer Blade (29.3 GiB) and 668-file, 61 MB payload as before; each implementation's own root
helper prepares and finalizes (from root-owned copies, as 2.5.0 requires; token on stdin), and its own
install code copies. A pattern was written to the stick's last MiB before every run.

| Run | prepare | install | finalize | total |
|---|---|---|---|---|
| C# round 1 | 4.11 s | 18.07 s | 0.17 s | 22.34 s |
| Rust round 1 | 3.43 s | 14.92 s | 0.08 s | 18.44 s |
| C# round 2 | 3.62 s | 28.64 s | 0.25 s | 32.51 s |
| Rust round 2 | 6.64 s | 17.99 s | 0.10 s | 24.72 s |

All four runs: every installed file identical to the payload, the same MBR, boot, backup boot, FSInfo and
FAT sectors (volume serial masked), the same folders, the last MiB erased, and the same `fsck.fat -n`
report. Its only note, "Label in boot sector is 'BADUPDATE', but there is no volume label in root
directory", is the formatter's long-standing behavior (DiscUtils) and the cause of ADR-021. Install times
are dominated by the stick's write-through speed and vary between rounds.

This run first found that both helpers failed every prepare on the label check (fixed by ADR-021).
