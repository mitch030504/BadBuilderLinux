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
