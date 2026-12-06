# 2026-12-07 — Releases ship the Rust app (v3.0.0)

Decided by: the user (Rust binaries as v3.0.0, via PR from feature/rust-port); recorded by Claude Code.

- `.github/workflows/release.yml` builds, tests and publishes `rust/app` for Linux and Windows with the
  same asset names; the C# app stays as the verified reference and is still built and tested in CI.
- The version number is the only intended behavior difference from C# v2.5.0 (rust/DECISIONS.md ADR-014).
- The lsblk `MD_UUID` column is dropped in both apps because it does not exist (ADR-013).
