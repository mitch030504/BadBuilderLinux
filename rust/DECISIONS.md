# Decisions

## ADR-001: Full standalone Rust rewrite
Status: accepted (2026-12-04)
Context: user explicitly requested the entire app rewritten in Rust.
Decision: preserve all current features on Linux and Windows; keep C# as reference, no runtime dependency on .NET in the finished binary.
Consequences: native disk backends, archives, download/cache integrity, preflight planning and interactive installation must all be ported.

## ADR-002: Native Rust menus
Status: accepted (2026-12-04)
Context: original uses Spectre.Console; user approved Rust menus preserving behavior.
Decision: preserve choices, confirmations, safety messages, formats, flags and exit codes; interactive terminal rendering may differ.
Consequences: CLI error/version cases stay exact; menus get behavioral tests instead of byte-for-byte Spectre rendering checks.

## ADR-003: Implement through completion
Status: accepted (2026-12-04)
Context: user instructed to finish the port until gate passes.
Decision: continue through units and validation without routine per-unit approvals. Concrete obligation attestations remain user decisions under the Rust Anything skill.

## ADR-004: Normalize only the build hash in version output
Status: accepted (2026-12-04)
Context: `--version` prints `2.2.0+<git commit>`, and the commit changes whenever the port is committed.
Decision: CLI cases use the `build-hash` normalizer (`\b[0-9a-f]{40}\b`); version text `2.2.0+` and exit codes stay exact.
Consequences: replay is repeatable across commits; any other version-output change still fails.

## ADR-005: Verification boundary for I/O-heavy services
Status: accepted (2026-12-06), written by the implementing agent; review welcome
Context: the first adapter covered only pure functions. Formatting, archives, installation, downloads
and environment lookups had Rust tests but no comparison with the original, and comparing them
surfaced real differences (DiscUtils layout, zip duplicates, 7z entries, homebrew menu flow, manifest
reading, redirects, PATH and HOME handling).
Decision: extend `PortOracle` with the operations listed in rust/verification/README.md. Mask only
values that come from the clock, the machine or the run (FAT volume serial, temporary paths, current
folder, passwd home, manifest time). Report install/download failures as failures, not by type, because
the original handles them all in one place; keep exact exception types for archives, where the
homebrew scan's catch filter makes the type observable.
Consequences: the formatter now reproduces DiscUtils' MBR and FAT32 layout byte for byte; the Rust port
follows the original's quirks recorded by these cases (e.g. a cache under the current folder when HOME
does not exist). Root-only and Windows-only paths stay outside the recorded comparison.

## ADR-006: Attest 1 family: export
Status: accepted (2026-12-06)
Context: the ledger cannot prove these families complete (`export`: partial, 1 listed, 0 not listed)
Decision: attested by a person, because BadBuilder is a CLI with no library API; its only public static method is the verification adapter's Execute, recorded with 1594 cases.
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-007: Attest 1 family: command
Status: accepted (2026-12-06)
Context: the ledger cannot prove these families complete (`command`: unknown, 0 listed, 0 not listed)
Decision: attested by a person, because No subcommands. Modes are no arguments (interactive menus, behavioral tests per ADR-002), --version, and --disk-helper prepare|finalize; all non-interactive forms are in rust/app-cases.
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-008: Attest 1 family: flag
Status: accepted (2026-12-06)
Context: the ledger cannot prove these families complete (`flag`: unknown, 0 listed, 0 not listed)
Decision: attested by a person, because Flags are --version, --disk-helper and the helper's --device --fingerprint --uid --gid --token --mount --workspace --cache; all exercised by rust/app-cases and the adapter's helper cases (including 18 --mount cases).
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-009: Attest 1 family: route
Status: accepted (2026-12-06)
Context: the ledger cannot prove these families complete (`route`: unknown, 0 listed, 0 not listed)
Decision: attested by a person, because BadBuilder is not a server and has no HTTP routes.
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-010: Attest 1 family: env
Status: accepted (2026-12-06)
Context: the ledger cannot prove these families complete (`env`: unknown, 0 listed, 0 not listed)
Decision: attested by a person, because The original reads XDG_CACHE_HOME, HOME, PATH, SUDO_UID and SUDO_GID (all compared by the adapter's cache_root, which and sudo_id cases) and LOCALAPPDATA on Windows only (covered by the Windows build and CI).
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-011: Attest 1 family: error-path
Status: accepted (2026-12-06)
Context: the ledger cannot prove these families complete (`error-path`: partial, 0 listed, 0 not listed)
Decision: attested by a person, because Archive, format, install, download/cache, HTTP fetch, path, helper-parse and environment error paths are compared with the original; root-, device- and Windows-only paths (live helper prepare/finalize, Windows backend) are verified by Rust tests and review only.
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-012: Build targets
Status: accepted (2026-12-06), written by the implementing agent from ADR-001
Context: ADR-001 requires Linux and Windows; the lift checklist builds the targets named here.
Decision: x86_64-unknown-linux-gnu and x86_64-pc-windows-msvc, built and tested in CI
(.github/workflows/ci.yml, job `rust`); x86_64-pc-windows-gnu is the local cross-check.
Consequences: the recorded CLI cases (rust/app-cases) and the 1594 adapter cases run on Linux only:
they were recorded there and encode Unix paths; Windows runs the unit and interactive tests.

## ADR-013: Drop lsblk's nonexistent MD_UUID column, in the port and the reference
Status: accepted (2026-12-07), by the implementing agent; flagged to the user for review before merge
Context: C# v2.5.0 runs `lsblk --output …,UUID,MD_UUID,MOUNTPOINTS`. No util-linux release has an
MD_UUID column (2.42.4 here: "lsblk: unknown column: MD_UUID"), so the original cannot enumerate disks on
Linux at all. Mirroring that would ship a Rust app whose target-drive menu always fails.
Decision: both the Rust app and the C# reference request the same columns without MD_UUID. The parsers
still read an `mduuid` key, so the recorded inventory fixtures are unchanged. A RAID member's UUID column
already carries the array UUID, so shared-UUID protection still covers mdraid members.
Consequences: the reference can be run on a real device again (needed for the real-USB comparison);
recorded cases are unaffected because inventory cases feed lsblk JSON directly.

## ADR-014: Release the Rust app as v3.0.0
Status: accepted (2026-12-07); the user chose "Rust binaries, as v3.0.0" and a PR from feature/rust-port
Context: the port reached parity with C# v2.5.0 (1851 adapter cases, 318 CLI cases).
Decision: rust/app, rust/core and rust/platform are 3.0.0, and .github/workflows/release.yml builds,
tests and publishes the Rust app (asset names unchanged). The version number is the only intended
difference from the reference (2.5.0), approved with the release: the CLI recording now normalizes a
version number at the start of a line (`release-version`, beside ADR-004's `build-hash`), so the
`version` case reads `[..]+[..]`, and the exact number is checked where it is defined: the release
workflow compares `--version` with rust/app/Cargo.toml and the interactive test with CARGO_PKG_VERSION. Linux is built on ubuntu-22.04 and the release fails if the binary needs a glibc
newer than 2.35; the Windows MSVC build links the C runtime statically (rust/app/.cargo/config.toml) and
embeds the original's requireAdministrator manifest (rust/app/windows/app.manifest).
Consequences: the C# app is no longer released; CI keeps building and testing it as the reference.
Supersedes the case counts in ADR-012.

## ADR-015: Attest 1 family: export
Status: accepted (2026-12-07)
Context: the ledger cannot prove these families complete (`export`: partial, 1 listed, 2 not listed)
Decision: attested by a person, because BadBuilder is a CLI with no library API; its only public static method is the verification adapter's Execute, recorded with 1851 cases from C# v2.5.0. The two sites the scan cannot read are not part of this family: BadBuilder/Services/InstallService.cs (a parse error in the scanner's C# grammar; the file compiles and is covered by the install and catalog_install cases) and scripts/verify_xeunshackle_max_release.py (a CI-only Python check).
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-016: Attest 1 family: command
Status: accepted (2026-12-07)
Context: the ledger cannot prove these families complete (`command`: unknown, 0 listed, 2 not listed)
Decision: attested by a person, because No subcommands. Modes are no arguments (interactive menus, behavioral tests per ADR-002), --version, and --disk-helper prepare|finalize; all non-interactive forms are in rust/app-cases (318 cases recorded from v2.5.0). The two sites the scan cannot read are not part of this family: BadBuilder/Services/InstallService.cs (a parse error in the scanner's C# grammar; the file compiles and is covered by the install and catalog_install cases) and scripts/verify_xeunshackle_max_release.py (a CI-only Python check).
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-017: Attest 1 family: flag
Status: accepted (2026-12-07)
Context: the ledger cannot prove these families complete (`flag`: unknown, 0 listed, 2 not listed)
Decision: attested by a person, because Flags are --version, --disk-helper and the helper's --device --fingerprint --uid --gid --mount --workspace --cache (since v2.5.0 the cleanup token comes on standard input, not --token); all exercised by rust/app-cases and the adapter's helper cases. The two sites the scan cannot read are not part of this family: BadBuilder/Services/InstallService.cs (a parse error in the scanner's C# grammar; the file compiles and is covered by the install and catalog_install cases) and scripts/verify_xeunshackle_max_release.py (a CI-only Python check).
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-018: Attest 1 family: route
Status: accepted (2026-12-07)
Context: the ledger cannot prove these families complete (`route`: unknown, 0 listed, 2 not listed)
Decision: attested by a person, because BadBuilder is not a server and has no HTTP routes. The two sites the scan cannot read are not part of this family: BadBuilder/Services/InstallService.cs (a parse error in the scanner's C# grammar; the file compiles and is covered by the install and catalog_install cases) and scripts/verify_xeunshackle_max_release.py (a CI-only Python check).
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-019: Attest 1 family: env
Status: accepted (2026-12-07)
Context: the ledger cannot prove these families complete (`env`: unknown, 0 listed, 2 not listed)
Decision: attested by a person, because The original reads XDG_CACHE_HOME, HOME, PATH, SUDO_UID and SUDO_GID (compared by the adapter's cache_root, which and sudo_id cases) and LOCALAPPDATA on Windows only (covered by the Windows build and CI); as root it sets PATH to the system directories and removes LD_PRELOAD, LD_LIBRARY_PATH, LD_AUDIT and LD_DEBUG for the commands it starts, which the Linux backend does too. The two sites the scan cannot read are not part of this family: BadBuilder/Services/InstallService.cs (a parse error in the scanner's C# grammar; the file compiles and is covered by the install and catalog_install cases) and scripts/verify_xeunshackle_max_release.py (a CI-only Python check).
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-020: Attest 1 family: error-path
Status: accepted (2026-12-07)
Context: the ledger cannot prove these families complete (`error-path`: unknown, 0 listed, 2 not listed)
Decision: attested by a person, because Archive, format, signature erase, install, download/cache, HTTP fetch, path, helper-parse, launch.ini, Peer Pressure, Windows drive-letter and environment error paths are compared with C# v2.5.0 (1851 cases); root-, device- and Windows-only paths (live helper prepare/finalize, the Windows WMI and Win32 calls) are verified by Rust tests and review. The two sites the scan cannot read are not part of this family: BadBuilder/Services/InstallService.cs (a parse error in the scanner's C# grammar; the file compiles and is covered by the install and catalog_install cases) and scripts/verify_xeunshackle_max_release.py (a CI-only Python check).
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-021: Accept a mount whose filesystem reports no label, in the port and the reference
Status: accepted (2026-12-07), by the implementing agent; flagged to the user for review before merge
Context: v2.5.0's helper requires findmnt's LABEL to be BADUPDATE. libblkid (util-linux 2.42 here) takes
LABEL only from a root-directory volume-label entry; the formatter, DiscUtils in C# and byte-identical in
Rust, writes the label only into the boot sector, so udev and findmnt report no label. On the real USB both
the C# and the Rust helper failed every prepare with "did not have the expected … label …".
Decision: both helpers accept an empty label and still reject a different one, as the Windows backend
already does with WMI's label. The source partition, filesystem type, owner and safety options are still
required, and the partition was just created on the revalidated disk.
Consequences: the formatted bytes stay identical to the original's (the recorded format cases are
unchanged); Linux file managers keep showing no label, as with every earlier release.
