# Port map: BadBuilderLinux

1 of 7 units have a Rust port; no original changed since it was recorded.

## Ports

| Unit | Crate | In Rust | Kept in the original | Cases | Last diff | Original | Last change |
| --- | --- | --- | --- | ---: | ---: | --- | --- |
| `BadBuilder/Verification/PortOracle.cs` | `rust/portoracle-rs` | `Execute` | - | 1851 | 1545/1803 | unchanged | 2026-12-06: lifted to pure Rust (1 unit), replay 38/38 |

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
| `BadBuilder/UI/` | ready | 195 | 0 | 77 |
| `BadBuilder/Configuration/` | ready | 418 | 0 | 74 |
| `BadBuilder/Program.cs` | ready | 92 | 0 | 82 |
| `BadBuilder/Application/` | caution | 760 | 0 | 30 |
| `BadBuilder/Services/` | caution | 2375 | 0 | 0 |
| `BadBuilder/Services/Disks/` | caution | 2187 | 0 | 0 |

Regenerate with `rust-anything map --write`. Commit this file: when the original changes upstream, the next map marks every port whose recording it outdated.
