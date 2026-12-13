use provider_client::*;
use serde_json::json;
use std::collections::HashMap;

#[test]
fn locked_fallback_order_preserved() {
    let r = direct_routes();
    assert_eq!(r.len(), 21);
    // Locked perfect fallback head (Suraj 2026-11-27), never reorder.
    assert_eq!(r[0].label, "experiential-deepseek-v4.1");
    assert_eq!(r[3].label, "beatapi-deepseek-free");
    assert_eq!(r[5].label, "gemini-3-flash-preview");
    assert_eq!(r[6].label, "gemini-3.1-flash-lite-minted");
    assert_eq!(r[20].label, "perplexity-sonar");
}

#[test]
fn env_loader_setdefault_and_quotes() {
    let p = std::env::temp_dir().join("provider_client_env_test");
    std::fs::write(&p, "# comment\nA=1\nB=\"two\"\nC='three'\nBADLINE\nA=override\n").unwrap();
    let mut env = HashMap::new();
    env.insert("A".to_string(), "preset".to_string());
    load_env_file(&p, &mut env);
    assert_eq!(env["A"], "preset");
    assert_eq!(env["B"], "two");
    assert_eq!(env["C"], "three");
}

#[test]
fn resolve_skips_missing_keys_and_appends_harness() {
    let mut env = HashMap::new();
    env.insert("HERMES_CUSTOM_BEATAPI_API_KEY".to_string(), "x".to_string());
    let routes = resolve_routes(&env);
    assert_eq!(routes.len(), 1 + 4);
    assert_eq!(routes[0].label, "direct:beatapi-deepseek-free");
    assert_eq!(routes[1].label, "harness:agnes/agnes-3.0-flash");
}

#[test]
fn payload_and_response_parity() {
    assert_eq!(payload("m", "hi"),
        json!({"model":"m","messages":[{"role":"user","content":"hi"}],"max_tokens":1200}));
    let ok = parse_response(&json!({"choices":[{"message":{"content":"  OK "}}],
        "usage":{"total_tokens":3},"model":"used"}), "m").unwrap();
    assert_eq!(ok.0, "OK");
    assert_eq!(ok.2, "used");
    assert!(parse_response(&json!({"error":{"code":429}}), "m").is_err());
    assert_eq!(parse_response(&json!({"choices":[{"message":{"content":""}}]}), "m")
        .unwrap_err(), "empty content");
}
