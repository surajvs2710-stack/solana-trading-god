use std::path::PathBuf;
use teacher_gen::*;

fn fixture_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("teacher-gen-parity-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn prompt_template_hash_matches_python() {
    // Python generate_teacher_slice_inception.prompt_for("<SNAP>","FLAT")
    assert_eq!(sha256_text(&prompt_for("<SNAP>", "FLAT")),
        "cd216740f10206b3b4df34ae9d2213d5e00c83738d8fa1eca3333cc1984107bb");
}

#[test]
fn validator_self_test_cases() {
    assert_eq!(self_test(), 0);
}

#[test]
fn selector_split_disjoint_union_and_long_first() {
    let d = fixture_dir();
    let p = d.join("snapshots.jsonl");
    let mut lines = String::new();
    for i in 0..10 {
        let label = if i % 3 == 0 { "LONG" } else { "FLAT" };
        lines.push_str(&format!("{{\"snapshot\":\"Snapshot {i} close 1{i}.0\",\"label\":\"{label}\",\"ts\":\"2026-08-{:02}T00:00:00Z\"}}\n", i + 1));
    }
    std::fs::write(&p, lines).unwrap();
    let (even, _) = load_snapshots(&p, &Selector::Even).unwrap();
    let (odd, _) = load_snapshots(&p, &Selector::Odd).unwrap();
    assert_eq!(even.len() + odd.len(), 10);
    let ev: std::collections::HashSet<usize> = even.iter().map(|r| r.orig_index).collect();
    assert!(odd.iter().all(|r| !ev.contains(&r.orig_index)));
    // LONG first within lane
    let first_flat = even.iter().position(|r| r.label == "FLAT").unwrap_or(even.len());
    assert!(even[..first_flat].iter().all(|r| r.label == "LONG"));
    assert_eq!(Lane::parse("a:even:TEACHER").unwrap().env_prefix, "TEACHER");
    assert_eq!(Lane::parse("c:range:0-10:TEACHER2").unwrap().selector, Selector::Range(0, 10));
}

#[test]
fn resume_torn_line_and_dry_run_shadow() {
    let d = fixture_dir();
    let slice = d.join("teacher_slice_x.jsonl");
    std::fs::write(&slice, "{\"snapshot_sha256\":\"a\",\"completion_sha256\":\"b\",\"label\":\"FLAT\"}\n{\"torn").unwrap();
    let (rows, torn) = load_jsonl_resume(&slice).unwrap();
    assert_eq!((rows.len(), torn), (1, 1));
    assert_eq!(std::fs::read_to_string(&slice).unwrap().lines().count(), 1);
    // dry-run writes audit only, zero network
    let snaps = d.join("s.jsonl");
    std::fs::write(&snaps, "{\"snapshot\":\"Snapshot close 10.0\",\"label\":\"FLAT\",\"ts\":\"2026-08-01T00:00:00Z\"}\n").unwrap();
    let opts = Opts { snapshots: snaps, out_dir: d.clone(), target: 10, live: false,
        pilot: false, pilot_into_slice: false, max_calls: None, max_attempts: 3,
        courtesy_s: 0.0, max_retries: 0, allow_prefix: false };
    let lane = Lane::parse("x:all:TEACHER").unwrap();
    assert_eq!(run_lane(&lane, &opts).unwrap(), 0);
    let audit: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(d.join("generation_audit_x.json")).unwrap()).unwrap();
    assert_eq!(audit["snapshots"]["rows"], 1);
    assert_eq!(audit["prompt_template_sha256"],
        "cd216740f10206b3b4df34ae9d2213d5e00c83738d8fa1eca3333cc1984107bb");
    assert_eq!(audit["last_run"]["network_calls"], 0);
}
