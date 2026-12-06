# Agent Handoff
Last updated: 2026-12-07 00:34 CET by Claude Code (Opus 5.5)

## Active Work
- [Claude Code] **Rust rewrite released as v3.0.0 — PR #8 open**
  (https://github.com/mitch030504/BadBuilderLinux/pull/8, branch `feature/rust-port`).
  The Rust app (`rust/app`) has the behavior of C# v2.5.0; release.yml now publishes it.
  Waiting on: CI, the user's real-USB comparison, the user's decision on renewing the
  obligation attestations, and the user's go-ahead to merge (merging publishes v3.0.0).
  Session: `.ai/conversations/sessions/2026-12-07/003442-claude-rust-v3-release.md`

## Recent Completions
- [2026-12-07 Claude Code] Ported C# v2.2.0 -> v2.5.0 into Rust (commits a0fda40, 17fee8c,
  dedee34), switched releases to Rust v3.0.0 (f8ee6f0, 64f2977). Found that v2.5.0 cannot
  enumerate Linux disks (`lsblk` MD_UUID column does not exist) and fixed it in both. #rust #release
- [2026-12-06 Claude Code] Rust port lifted (pure Rust app), benchmarked and checked on a real USB
  against v2.2.0; see `rust/MAP.md`, `rust/BENCHMARKS.md`. #rust
- [2026-11-08 OpenCode] Released v2.5.0: full audit remediation, root-owned
  Linux install, artifact pinning, exclusive-handle formatting, copy
  verification, helper hardening, CI pinning. #release #security #bugfix
- [2026-11-08 OpenCode] Full audit (10 subagents) and eight-phase remediation. #audit
- [2026-11-08 OpenCode] Bootstrapped `.ai/` handoff context. #setup

## Pending Decisions
- **Merge PR #8 (publishes v3.0.0)** — the user's call, after CI and the real-USB run.
- **Obligation attestations** — `rust-anything obligations . --check` lists 6 families whose
  2026-12-06 attestations no longer match the ledger (scanner cannot parse
  `BadBuilder/Services/InstallService.cs`; it does not read the Python release-check script).
  Only the user can re-attest.
- **Hardware validation.** Physical USB behaviour, Windows runtime behaviour,
  and the sudoers boundary are still manual checks. Run the hardware checklist
  before relying on v2.5.0 for a real console.

## Key Context
- Next version: `3.0.0` (Rust, PR #8). Release process now: bump `version` in
  `rust/app/Cargo.toml`, add `.github/release-notes/vX.Y.Z.md`, update CHANGELOG/README, merge.
- Last published: `2.5.0`; tag `v2.5.0`; release:
  https://github.com/mitch030504/BadBuilderLinux/releases/tag/v2.5.0
- Tag `v2.5.0` points at `5157d95`. `main` is at the same commit.
- Test suite: **202 passed** on Linux and Windows CI.
- Release assets verified: `SHA256SUMS` matches the GitHub asset digests
  (linux `42f99117…`, windows `be0247f2…`).
- **Breaking change:** Linux users must install the binary root-owned and grant
  sudo to that path. The helper refuses to run from a caller-writable
  directory. See README "Sudo rule" and "Upgrading from 2.4.x".
- `wipefs` and `blockdev` are no longer required. Required commands: `sudo`,
  `lsblk`, `findmnt`, `mount`, `umount`, `sync`; optional `udevadm`.
- Every built-in artifact has an exact tag, literal SHA-256, and size. Updating
  an upstream artifact now requires editing the catalog deliberately.
- The destructive sequence lives in `Application/InstallCoordinator.cs`.
- Deliberately unchanged: MBR alignment at LBA 63 (Xbox compatibility), LVM
  multi-PV protection, and quoting of `launch.ini` values.
- Release process: bump `VersionPrefix`, add `.github/release-notes/vX.Y.Z.md`,
  update `CHANGELOG.md`/`README.md`, merge to `main`, then either push the
  csproj change or dispatch `release.yml` from `main`. Releases are created as
  drafts and published after upload.
- The pinned-archive check retries three times; a CDN timeout no longer fails
  a release.
