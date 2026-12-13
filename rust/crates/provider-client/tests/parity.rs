use provider_client::*;
use serde_json::json;
use std::collections::HashMap;

#[test]
fn example_routes_parse_in_order() {
    // Shipped routes are placeholders; order in file = fallback order.
    let r = parse_routes(include_str!("../routes.example.json"));
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].label, "example-provider-a");
    assert_eq!(r[1].label, "example-provider-b");
    // Object shape {"routes": [...]} is also accepted.
    let wrapped = parse_routes(r#"{"routes":[{"label":"x","base":"https://e.example/v1","key_env":"X_KEY","model":"m"}]}"#);
    assert_eq!(wrapped.len(), 1);
    assert_eq!(wrapped[0].key_env, "X_KEY");
    assert!(parse_routes("not json").is_empty());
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
fn resolve_skips_missing_keys_and_appends_gateway() {
    let mut env = HashMap::new();
    env.insert("EXAMPLE_PROVIDER_A_API_KEY".to_string(), "x".to_string());
    env.insert("MODEL_ROUTE_MODELS".to_string(), "gateway-model-1,gateway-model-2".to_string());
    let routes = resolve_routes(&env);
    assert_eq!(routes.len(), 1 + 2);
    assert_eq!(routes[0].label, "direct:example-provider-a");
    assert_eq!(routes[1].label, "harness:gateway-model-1");
    assert_eq!(routes[2].label, "harness:gateway-model-2");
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
