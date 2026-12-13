use std::process::Command;
#[test]
fn synthetic_fixture_parity() {
    let home = std::env::var("HOME").unwrap();
    let base = format!("{home}/workspace/solana_trading_factory_8b/kaggle_benchmarks");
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
