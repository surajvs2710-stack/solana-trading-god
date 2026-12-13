use data_tools::pycompat::{py_dumps, py_dumps_indent1, py_float_str, py_round, sha256_hex, PyRandom};
use std::process::Command;

fn tmpdir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("data-tools-parity-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn pyrandom_cpython_vectors() {
    let mut r = PyRandom::new(15);
    assert_eq!(r.random(), 0.965242141552123);
    assert_eq!(r.random(), 0.011654693792141124);
    let mut v: Vec<i32> = (0..10).collect();
    PyRandom::new(15).shuffle(&mut v);
    assert_eq!(v, vec![5, 9, 2, 4, 7, 6, 1, 8, 0, 3]);
    let mut v: Vec<i32> = (0..10).collect();
    PyRandom::new(20261213).shuffle(&mut v);
    assert_eq!(v, vec![1, 0, 2, 8, 6, 3, 7, 9, 5, 4]);
    assert_eq!(PyRandom::new(0).random(), 0.8444218515250481);
}

#[test]
fn sha256_and_py_json() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(py_float_str(100.0), "100.0");
    assert_eq!(py_float_str(0.63), "0.63");
    assert_eq!(py_float_str(1e-5), "1e-05");
    assert_eq!(py_round(2.5, 0), 2.0);
    assert_eq!(py_round(3.5, 0), 4.0);
    let v = serde_json::json!({"a": 1, "b": [1.5, "x"]});
    assert_eq!(py_dumps(&v), "{\"a\": 1, \"b\": [1.5, \"x\"]}");
    assert_eq!(
        py_dumps_indent1(&v),
        "{\n \"a\": 1,\n \"b\": [\n  1.5,\n  \"x\"\n ]\n}"
    );
}

#[test]
fn audit_and_v15_byte_identical_to_live() {
    // Byte-parity against the author's private factory data (not shipped).
    // Set STG_FACTORY_DIR to that data root to run; skips when unset.
    let Ok(factory) = std::env::var("STG_FACTORY_DIR") else {
        eprintln!("skip: STG_FACTORY_DIR not set (private factory data not shipped)");
        return;
    };
    let d = tmpdir("audit-v15");
    let audit_out = d.join("audit_shadow.jsonl");
    let out = Command::new(env!("CARGO_BIN_EXE_data-tools"))
        .args(["build-audit-dataset", "--src", &format!("{factory}/v15_work/teacher_snapshots/snapshots.jsonl"), "--out", audit_out.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(
        sha256_hex(&std::fs::read(&audit_out).unwrap()),
        "7867fdbd5539bdd319c9593c735824aa35f86fc0edc29ffdf656b7a2e4e555b5"
    );

    let v15_out = d.join("v15_shadow.jsonl");
    let out = Command::new(env!("CARGO_BIN_EXE_data-tools"))
        .args(["build-v15", "--root", &factory, "--out", v15_out.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(
        sha256_hex(&std::fs::read(&v15_out).unwrap()),
        "ea5ff0dd18038c6a116cf91ec48a2f2fb84a71b7a86dbc975ffddbcbc3c6b24c"
    );
    let _ = factory;
}

#[test]
fn score_teachers_self_test_and_live_guard() {
    let out = Command::new(env!("CARGO_BIN_EXE_data-tools"))
        .args(["score-teachers", "--self-test"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("self-test PASS"));
    // Bare run defaults to live dir and must refuse to overwrite live scores.
    let out = Command::new(env!("CARGO_BIN_EXE_data-tools"))
        .args(["score-teachers"])
        .output()
        .unwrap();
    assert!(!out.status.success());
}

/// Full v14 rebuild: ~51s, streams 24 OKX L2 days. Run explicitly:
/// cargo test -p data-tools -- --ignored v14
#[test]
#[ignore]
fn v14_slices_byte_identical_to_live() {
    let d = tmpdir("v14");
    let out = Command::new(env!("CARGO_BIN_EXE_data-tools"))
        .args(["build-v14-slices", "--out-dir", d.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    for (name, want) in [
        ("perp_context.jsonl", "0148e282bea561798874025315f183ca25660a797eff64c3d264d952788f339f"),
        ("kraken_flow.jsonl", "093e75e024494c35826e5f1c63e9f2c2acc6878d582330051ec428a1d12ad94c"),
        ("okx_context.jsonl", "59f9167df392dc449ce490a5b85ebf72998120673dc4b7c0e677b9d2535e1ef5"),
        ("holdout_probe.jsonl", "155409029735a4ac4dc4fa855762b8415be27f3e0ba5071c4b9f9a9d8ff5afc9"),
    ] {
        assert_eq!(sha256_hex(&std::fs::read(d.join(name)).unwrap()), want, "{name}");
    }
}
