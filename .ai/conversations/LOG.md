# Agent Log

---
## 2026-11-07 20:50 CET — OpenCode (DeepSeek V4.1 Flash) #bugfix #deploy
**Task:** Fix the 12 findings from the full repository audit and publish a release.
**Outcome:** Fixed disk-safety, FAT32 planning, FreeMyXe, Peer Pressure FATX, launch.ini preflight, cleanup recovery, download fallback/timeout, collision-performance, and dead-UI issues. Added regression coverage, updated docs, and published v2.4.1.
**Files:** `BadBuilder/`, `BadBuilder.Tests/`, `README.md`, `CHANGELOG.md`, `.github/release-notes/v2.4.1.md`, `BadBuilder/BadBuilder.csproj`
**Next:** No active work; start from a new user request or audit.

---
## 2026-11-08 11:04 CET — OpenCode (DeepSeek V4.1 Flash) #setup
**Task:** Bootstrap the shared agent-handoff context.
**Outcome:** Created `.ai/PROJECT.md`, `PATHS.md`, `PLAN.md`, `HANDOFF.md`, `LOG.md`, a v2.4.1 decision record, and a bootstrap session file. Injected the always-active handoff snippet into `AGENTS.md`, `CLAUDE.md`, `codex.md`, and `.github/copilot-instructions.md`.
**Files:** `.ai/`, `AGENTS.md`, `CLAUDE.md`, `codex.md`, `.github/copilot-instructions.md`
**Next:** Future agents should read the four `.ai/` startup files before work and write back after file changes or decisions.

---
## 2026-11-08 12:03 CET — OpenCode (DeepSeek V4.1 Flash) #audit #security #bugfix
**Task:** Full repository audit (10 parallel subagents) followed by an eight-phase remediation sweep.
**Outcome:** Pinned all 12 artifacts and removed the server-digest trust anchor; confined the download manifest; added `O_EXCL` handle-bound formatting and GPT erasure; tightened Linux eligibility, protected paths, and multi-device protection; added Windows volume-GUID locking, sector-size rejection, and flush-on-finalize; made copy success verifiable; hardened the sudo helper and made stale leases recoverable; fixed FAT32/launch.ini/capacity correctness; pinned CI actions, added lock files, release guards, and provenance. Test suite 135 → 202, all passing.
**Files:** `BadBuilder/`, `BadBuilder.Tests/`, `.github/workflows/`, `scripts/`, `README.md`, `CHANGELOG.md`, `SECURITY.md`, `global.json`, `NuGet.config`, `packages.lock.json`
**Branch:** `audit/full-sweep` (8 commits, not merged)
**Next:** Hardware validation on a disposable USB stick; decide whether this ships as 2.5.0 because the Linux install workflow changed.

---
## 2026-11-08 12:50 CET — OpenCode (DeepSeek V4.1 Flash) #release
**Task:** Prepare and publish BadBuilderLinux v2.5.0.
**Outcome:** Bumped to 2.5.0, added release notes, moved the changelog entry, documented the root-owned Linux install and sudoers rule, fixed three Windows-only test assumptions, and made the pinned-archive check retry on CDN timeouts. Merged to `main` and published `v2.5.0` at `5157d95`. Assets verified against `SHA256SUMS` and GitHub asset digests.
**Files:** `BadBuilder/BadBuilder.csproj`, `.github/release-notes/v2.5.0.md`, `CHANGELOG.md`, `README.md`, `BadBuilder.Tests/`, `scripts/verify_xeunshackle_max_release.py`
**Next:** Hardware validation on a disposable USB stick on Linux and Windows.

---
## 2026-12-07 00:34 CET — Claude Code (Opus 5.5) #rust #release
**Task:** Sync the Rust port with C# v2.5.0 and release it as v3.0.0.
**Outcome:** Ported v2.2.0 -> v2.5.0; 1851 adapter and 318 CLI cases recorded from v2.5.0 all match; release.yml publishes Rust; PR #8 open. Found and fixed the v2.5.0 lsblk MD_UUID bug.
**Files:** `rust/`, `.github/workflows/release.yml`, `.github/release-notes/v3.0.0.md`, `README.md`, `CHANGELOG.md`, `BadBuilder/Verification/PortOracle.cs`, `BadBuilder/Services/Disks/LinuxDiskBackend.cs`
**Next:** User runs the real-USB comparison, decides on re-attesting obligations, and approves the merge.

---
## 2026-12-07 09:17 CET — Claude Code (Opus 5.5) #ci
**Task:** Watch PR #8 CI after the Windows test fix and attestation renewal.
**Outcome:** All checks pass on the latest commit (Rust and C#, Linux and Windows).
**Next:** User runs the real-USB comparison and approves the merge (merging publishes v3.0.0).

---
## 2026-12-07 09:28 CET — Claude Code (Opus 5.5) #hardware #bugfix
**Task:** Real-USB comparison of C# v2.5.0 and Rust v3.0.0.
**Outcome:** First run: both helpers rejected every mount (findmnt reports no LABEL for the DiscUtils-style FAT32). Fixed in both (ADR-021). Rerun: all four runs identical (layout, files, last MiB erased, fsck report).
**Files:** `BadBuilder/Services/Disks/LinuxDiskHelper.cs`, `rust/platform/src/linux.rs`, `rust/DECISIONS.md`, `rust/BENCHMARKS.md`
**Next:** User approves merging PR #8 (publishes v3.0.0).
