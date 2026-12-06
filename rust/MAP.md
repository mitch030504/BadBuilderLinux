# BadBuilder Rust port

Goal: standalone Rust CLI preserving every feature on Linux and Windows. C# stays as reference.
User approved native Rust menus and semantic terminal equivalence on 2026-12-04.

Status (2026-12-06): **lifted**. `rust/app` is a pure Rust app; nothing falls back to the original.

## Units

- Coupled core (configuration, archives, downloads, install, formatting, paths): done; rust/core.
- Live disk backends (Linux helper, Windows): done; rust/platform.
- Recorded verification adapter: done; BadBuilder/Verification/PortOracle.cs + rust/portoracle-rs.
  1594 cases recorded from the original, 1594 match; replayed by `cargo test` (tests/recorded_cases.rs).
- Entry point: done; rust/app. 42 CLI cases replay against the lifted binary (tests/app_cases.rs).

Measured state: [PORT_MAP.md](PORT_MAP.md). It lists the C# folders as "not ported" because only the
adapter is a bridged unit; their Rust lives in rust/core and rust/platform.

## Evidence and decisions

- [Decisions](DECISIONS.md) (ADR-005 verification boundary, ADR-006..011 attestations, ADR-012 targets),
  [terms](GLOSSARY.md), [research](research/), [handoff](HANDOFF.md),
  [verification boundary](verification/README.md).
- Obligations: nothing blocks; 6 families attested by the user on 2026-12-06.
- Original suite: 55 passing C# tests (43 original + adapter tests).

## Open

- Real USB (2026-12-06): the Linux helper's prepare/install/finalize matched the original byte for
  byte on a SanDisk Cruzer Blade; speed and results in [BENCHMARKS.md](BENCHMARKS.md).
- Not compared with the original: the Windows backend at runtime. Covered by Rust tests and review.
- Cutover is the user's decision: releases still publish the C# binary.
