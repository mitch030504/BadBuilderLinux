# Handoff: BadBuilder Rust port

Updated 2026-12-06 by Claude Code (Opus 5.5). Load the `rust-anything` skill and its whole-app.md.
Under aisw the skill lives in ~/.claude/skills/rust-anything, not in the profile dir.

## In progress (2026-12-06): sync with C# v2.5.0, then release Rust as v3.0.0

User decisions: port the 53 commits on main (v2.2.0 -> v2.5.0) into Rust, re-verify against the
2.5.0 C# (adapter, CLI cases, real USB), then release the Rust binaries as v3.0.0 (release.yml switched
to Rust). Branch feature/rust-port (pushed), main merged in at 92a667b. Baseline gap: 111 of 1183
adapter inputs differ (fat_path, sanitize, catalog, launch, helper, install, catalog_install, cached,
download, which). Order: FileServices/XboxPath -> LaunchIni -> catalog/PeerPressure -> downloads ->
install/coordinator -> ProcessRunner -> formatter/exclusive handle -> Linux disks/helper/protected
paths/cleanup store -> Windows backend -> BuilderApp/UI.

## Where it stands

- Lifted: `rust/app` is a pure Rust binary (`cargo build --release` in rust/app). No fallback.
- Proof: 1594/1594 adapter cases (rust/portoracle-rs/cases.jsonl, replayed by `cargo test`), 42/42 CLI
  cases (`rust-anything app replay . --build rust/app/target/debug/badbuilder`), C# suite 55/55.
- fmt, clippy -D warnings and tests pass for core, platform, portoracle-rs and app; Windows target
  clippy-clean and core tests pass under Wine. CI job `rust` added (not yet run on GitHub).
- Obligations: nothing blocks (6 families attested, ADR-006..011).
- The lift removed the C# bridge: to re-record after changing PortOracle.cs, run
  `rust-anything bridge` again or compare with the scratch harness approach in verification/README.md.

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
