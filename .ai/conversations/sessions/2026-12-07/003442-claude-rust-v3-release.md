# 2026-12-07 00:34 CET — Claude Code (Opus 5.5): sync the Rust port with v2.5.0, release v3.0.0

## Task
User: "go ahead and commit then push a new release", then chose: sync the Rust port with C# v2.5.0
first, release the Rust binaries as v3.0.0, via branch `feature/rust-port` and a PR to main.

## Done
- Ported the 53 commits of v2.2.0 -> v2.5.0 (commits a0fda40, 17fee8c, dedee34): disks and the
  sudo helper, install planning and copying, cleanup store, Peer Pressure, staged launch.ini,
  app flow, Windows backend and manifest.
- Verification: 1851 adapter cases recorded from v2.5.0 and 318 CLI cases match; C# suite 214/214.
- Release (f8ee6f0, 64f2977): versions 3.0.0, release.yml builds Rust, release notes, changelog,
  README, ADR-013/ADR-014 in rust/DECISIONS.md. PR #8 opened.

## Found
- C# v2.5.0 asks lsblk for `MD_UUID`, a column util-linux does not have, so it cannot list disks on
  Linux. Fixed in both (one line in BadBuilder/Services/Disks/LinuxDiskBackend.cs).
- The adapter's MBR fixture builder produced 506-byte sectors; old-MBR format cases had never run.
- info.txt indentation differed from the original (fixed).

## Open
- Real-USB comparison (needs the user's sudo): scratch `device_test.sh` + `compare_device.py`.
- Obligation attestations need renewing by the user.
- Merge PR #8 only after the user confirms; merging publishes v3.0.0.

## References
rust/MAP.md, rust/HANDOFF.md, rust/DECISIONS.md, rust/verification/README.md
