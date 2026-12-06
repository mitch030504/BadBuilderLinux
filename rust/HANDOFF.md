# Handoff: BadBuilder Rust port

Updated 2026-12-07 by Claude Code (Opus 5.5). Load the `rust-anything` skill and its whole-app.md.
Under aisw the skill lives in ~/.claude/skills/rust-anything, not in the profile dir.

## In progress (2026-12-07): v3.0.0 release of the Rust app

Done: the 53 commits of C# v2.2.0 -> v2.5.0 are ported (commits a0fda40, 17fee8c, dedee34 and the
release commit). 1851 adapter cases recorded from 2.5.0 and 318 CLI cases all match; fmt, clippy
(Linux and the Windows GNU target) and tests pass. release.yml now builds the Rust app (ADR-014);
versions are 3.0.0; release notes in .github/release-notes/v3.0.0.md.

Found and fixed upstream: C# v2.5.0 asks lsblk for a nonexistent MD_UUID column, so it cannot list
disks on Linux (ADR-013, fixed on both sides). Port bug fixed: info.txt now keeps the original's
four-space indentation.

Left: (1) the user runs the real-USB comparison: `SUDO_ASKPASS=<scratch>/askpass.sh sudo -A bash
<scratch>/device_test.sh`, then `python3 -I <scratch>/compare_device.py` (scratch scripts, not in
the repo; they install root-owned copies because the 2.5.0 helper refuses caller-writable binaries);
(2) the user decides whether to renew the 6 obligation attestations (the ledger changed, see MAP.md);
(3) push feature/rust-port, open the PR, wait for CI, and merge only after the user confirms: the
merge publishes v3.0.0.

## Where it stands

- Lifted: `rust/app` is a pure Rust binary (`cargo build --release` in rust/app). No fallback.
- Proof: 1851/1851 adapter cases recorded from C# v2.5.0 (rust/portoracle-rs/cases.jsonl, replayed by
  `cargo test`), 318/318 CLI cases (`rust-anything app replay . --build rust/app/target/debug/badbuilder`).
- fmt, clippy -D warnings and tests pass for core, platform, portoracle-rs and app; Windows target
  clippy-clean and core tests pass under Wine. CI job `rust` added (not yet run on GitHub).
- Obligations: the 6 attestations (ADR-006..011) need renewing by the user; see MAP.md.
- Re-recording after changing PortOracle.cs: `rust-anything record portoracle-rs --inputs
  verification/core-inputs.jsonl` from rust/, then `cargo test` in rust/portoracle-rs (`rust-anything
  diff` rebuilds a stale pre-lift bridge; do not commit the .so it writes).

## Behavior fixed on 2026-12-05/06 (all found by comparing with the original)

FAT32 layout now matches DiscUtils; zip duplicates rejected; zip/RAR/7z links and tar FIFOs extracted as
files; 7z directories and empty files; empty tar and signature-only RAR; exact SharpCompress failure
kinds; homebrew menu flow; manifest reading (missing/offset-less time, duplicate keys); HTTP status and
redirects; PATH empty entries; HOME fallback and existence; run-root trailing slash; `--mount` trailing
slash; Windows cache paths without `\\?\`; `--version=1` usage message.

## Benchmarks and real-USB test (2026-12-06)

See [BENCHMARKS.md](BENCHMARKS.md). The Rust app is 1.2x-512x faster than the original except the
disk-bound install copy and USB writes (equal), and uses 3-5 MB instead of 28-168 MB. On a real USB stick
both produce identical results. Fixed by these runs: the helper's partition re-read race (exclusive lock
until `blockdev --rereadpt`), slow 1 TiB formatting (16 MiB writes), whole-file read for RAR detection.

## Next (user decisions)

1. Cutover: switch releases from the C# binary to rust/app (CI publish job), retire or keep the C#.
2. Optional reshape pass: point rust/app at badbuilder-core directly instead of through portoracle-rs.
