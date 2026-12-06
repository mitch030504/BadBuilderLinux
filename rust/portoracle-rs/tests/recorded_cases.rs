//! Replays every case recorded from the C# original (`cases.jsonl`, written by `rust-anything
//! record`) against the Rust port. The lift removed the bridge to the original; this keeps the
//! recorded behavior checked by `cargo test`. The cases encode Unix paths and sparse files.
#![cfg(target_os = "linux")]

#[test]
fn every_recorded_case_matches_the_original() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/cases.jsonl");
    let cases = std::fs::read_to_string(path).expect("cases.jsonl is readable");
    let mut total = 0;
    let mut failures = Vec::new();
    for (index, line) in cases.lines().enumerate() {
        let case: serde_json::Value = serde_json::from_str(line).expect("each case is JSON");
        let input = case["args"][0].as_str().map(str::to_owned);
        let expected = case["ok"].as_str().expect("each case has an `ok` result");
        let actual = portoracle_rs::port::execute(input);
        total += 1;
        if actual.as_deref() != Ok(expected) {
            failures.push(index + 1);
        }
    }
    assert!(total > 1500, "only {total} cases were found");
    assert!(
        failures.is_empty(),
        "{} of {total} recorded cases differ; first lines: {:?}",
        failures.len(),
        &failures[..failures.len().min(10)]
    );
}
