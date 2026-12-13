use std::process::Command;

/// Parity against the author's private audit fixtures. Those fixtures are
/// not shipped in this repo; set AUDIT_FIXTURE_DIR to a directory containing
/// audit_dataset.jsonl and fixtures/{synthetic_responses.jsonl,
/// synthetic_score.json} to run it. Skips (passes) when unset/absent.
#[test]
fn synthetic_fixture_parity() {
    let Ok(base) = std::env::var("AUDIT_FIXTURE_DIR") else {
        eprintln!("skip: AUDIT_FIXTURE_DIR not set (private fixtures not shipped)");
        return;
    };
    if !std::path::Path::new(&format!("{base}/audit_dataset.jsonl")).exists() {
        eprintln!("skip: {base}/audit_dataset.jsonl absent");
        return;
    }
    let out = Command::new(env!("CARGO_BIN_EXE_audit-score"))
        .args(["--dataset", &format!("{base}/audit_dataset.jsonl"),
               "--responses", &format!("{base}/fixtures/synthetic_responses.jsonl")])
        .output().unwrap();
    assert!(out.status.success());
    let got: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let want: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(format!("{base}/fixtures/synthetic_score.json")).unwrap()).unwrap();
    assert_eq!(got, want);
}
