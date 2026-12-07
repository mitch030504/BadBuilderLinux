# BadBuilder Rust port

Goal: standalone Rust CLI preserving every feature on Linux and Windows. C# stays as reference.
User approved native Rust menus and semantic terminal equivalence on 2026-12-04.

Status (2026-12-07): **lifted, synced with C# v2.5.0, released as v3.0.0** (PR from feature/rust-port).
`rust/app` is a pure Rust app; nothing falls back to the original.

## Units

- Coupled core (configuration, archives, downloads, install, formatting, paths): done; rust/core.
- Live disk backends (Linux helper, Windows): done; rust/platform.
- Recorded verification adapter: done; BadBuilder/Verification/PortOracle.cs + rust/portoracle-rs.
  1851 cases recorded from the original v2.5.0, 1851 match; replayed by `cargo test`
  (tests/recorded_cases.rs). Re-record with `rust-anything record portoracle-rs --inputs
  verification/core-inputs.jsonl` (from rust/); `rust-anything diff` no longer works after the lift
  (it rebuilds a stale bridge), so `cargo test` is the check.
- Entry point: done; rust/app. 318 CLI cases recorded from v2.5.0 replay against the lifted binary
  (tests/app_cases.rs, `rust-anything app replay . --build rust/app/target/debug/badbuilder`).

Measured state: [PORT_MAP.md](PORT_MAP.md). It lists the C# folders as "not ported" because only the
adapter is a bridged unit; their Rust lives in rust/core and rust/platform.

## Evidence and decisions

- [Decisions](DECISIONS.md) (ADR-005 verification boundary, ADR-006..011 attestations, ADR-012 targets,
  ADR-013 lsblk MD_UUID fix, ADR-014 v3.0.0 release, ADR-015..020 attestations),
  [terms](GLOSSARY.md), [research](research/), [handoff](HANDOFF.md),
  [verification boundary](verification/README.md).
- Obligations: nothing blocks. The user re-attested all 6 families on 2026-12-07 (ADR-015..020) after
  the ledger changed (two sites the scanner cannot read: InstallService.cs, the Python release check).
- Original suite: 55 passing C# tests (43 original + adapter tests).

## Open

- Real USB (2026-12-07, C# v2.5.0 vs Rust v3.0.0): prepare/install/finalize identical byte for byte on a
  SanDisk Cruzer Blade, last MiB erased; results in [BENCHMARKS.md](BENCHMARKS.md). It found that both
  helpers rejected every mount on its missing label (ADR-021, fixed in both).
- Not compared with the original at runtime: the Windows backend's WMI and Win32 calls. Its pure parts
  (disk index, device paths, drive-letter selection) are recorded cases.
- Cutover done: .github/workflows/release.yml publishes the Rust binaries (ADR-014).
