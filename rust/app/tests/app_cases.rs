//! Replays rust/app-cases, recorded from the C# original on Linux; on Windows both programs
//! answer the helper cases with "available only on Linux" instead.
#![cfg(target_os = "linux")]
// Automatically skipped cases: []
#[test]
fn recorded_cases() {
    trycmd::TestCases::new()
        .register_bin(
            "badbuilder-reference",
            std::path::Path::new(env!("CARGO_BIN_EXE_badbuilder")),
        )
        .case("../app-cases/*.toml");
}
