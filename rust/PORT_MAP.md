# Port map: BadBuilderLinux

1 of 7 units have a Rust port; no original changed since it was recorded.

## Ports

| Unit | Crate | In Rust | Kept in the original | Cases | Last diff | Original | Last change |
| --- | --- | --- | --- | ---: | ---: | --- | --- |
| `BadBuilder/Verification/PortOracle.cs` | `rust/portoracle-rs` | `Execute` | - | 1594 | 1594/1594 | unchanged | 2026-12-06: lifted to pure Rust (1 unit), replay 38/38 |

## Whole app

| Glue | Runs |
| --- | --- |
| `rust/app/src/units/application.rs` | Rust only |
| `rust/app/src/units/entry.rs` | Rust only |
| `rust/app/src/units/portoracle.rs` | Rust only |

## Not ported yet

In the order `analyze` suggests.

| Unit | Status | Lines | Exports | Readiness |
| --- | --- | ---: | ---: | ---: |
| `BadBuilder/Configuration/` | ready | 275 | 0 | 81 |
| `BadBuilder/Program.cs` | ready | 92 | 0 | 82 |
| `BadBuilder/UI/` | ready | 205 | 0 | 67 |
| `BadBuilder/Application/` | caution | 536 | 0 | 35 |
| `BadBuilder/Services/` | caution | 1499 | 0 | 0 |
| `BadBuilder/Services/Disks/` | caution | 1382 | 0 | 0 |

Regenerate with `rust-anything map --write`. Commit this file: when the original changes upstream, the next map marks every port whose recording it outdated.
