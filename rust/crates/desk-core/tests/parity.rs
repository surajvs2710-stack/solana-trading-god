use desk_core::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;

fn golden() -> Value {
    serde_json::from_str(include_str!("fixtures/golden.json")).unwrap()
}
fn base() -> PathBuf { PathBuf::from(std::env::var("DESK_BASE_DIR").unwrap_or_else(|_| "/example/solana-desk".into())) }
fn cfg() -> Config { Config::defaults(&base()) }
fn snap() -> Value { json!({"price_usd":57.67,"chg_1h":3.5,"chg_24h":7.2,"volume_24h":5000000,"mcap":30000000000u64,"day_range_pct":4}) }
fn close(a: &Value, b: &Value, path: &str) {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            assert!((x - y).abs() <= 1e-12 * y.abs().max(1.0), "{}: {} vs {}", path, x, y);
        }
        (Value::Array(x), Value::Array(y)) => {
            assert_eq!(x.len(), y.len(), "{}", path);
            for (i, (u, v)) in x.iter().zip(y).enumerate() { close(u, v, &format!("{}[{}]", path, i)); }
        }
        (Value::Object(x), Value::Object(y)) => {
            assert_eq!(x.keys().collect::<Vec<_>>(), y.keys().collect::<Vec<_>>(), "keys {}", path);
            for k in x.keys() { close(&x[k], &y[k], &format!("{}.{}", path, k)); }
        }
        _ => assert_eq!(a, b, "{}", path),
    }
}

#[test]
fn parity_golden() {
    let g = golden();
    let c = cfg();
    close(&c.to_json(false), &g["config_defaults"], "config");
    let rt: Vec<Value> = [0.0, 0.05, 0.01, 1.0].iter().map(|a| {
        let v = c.round_trip_cost_pct(*a);
        if v.is_finite() { jn(v) } else { json!("Infinity") }
    }).collect();
    close(&json!(rt), &g["roundTrip"], "roundTrip");
    close(&json!([c.edge_check(0.05, 0.0), c.edge_check(0.001, 0.0), c.edge_check(0.05, 5.0)]), &g["edge"], "edge");
    let vb = [
        json!({"amountSol":0.05,"openPositions":0,"dailyLossSol":0,"liquidityUsd":100000,"balanceSol":1}),
        json!({"amountSol":0,"openPositions":0,"dailyLossSol":0}),
        json!({"amountSol":0.06,"openPositions":0,"dailyLossSol":0}),
        json!({"amountSol":0.04,"openPositions":1,"dailyLossSol":0}),
        json!({"amountSol":0.04,"openPositions":0,"dailyLossSol":0.015}),
        json!({"amountSol":0.04,"openPositions":0,"dailyLossSol":0,"totalLossSol":0.03}),
        json!({"amountSol":0.04,"openPositions":0,"dailyLossSol":0,"liquidityUsd":1000}),
        json!({"amountSol":0.04,"openPositions":0,"dailyLossSol":0,"balanceSol":0.045}),
        json!({"amountSol":0.001,"openPositions":0,"dailyLossSol":0}),
    ];
    close(&json!(vb.iter().map(|a| c.validate_buy(a)).collect::<Vec<_>>()), &g["validateBuy"], "validateBuy");

    let trades: Vec<Value> = (0..20).map(|i| json!({"pnl_pct": if i % 4 == 0 { -1 } else { 2 }})).collect();
    let curve = [100.0, 101.0, 102.5, 101.8, 104.0, 106.0, 105.0, 108.0, 110.0, 109.0, 112.0];
    let strip = |mut v: Value| { v.as_object_mut().unwrap().remove("evaluated_at"); v };
    close(&strip(evaluate_gate(&[], &[], None, 0)), &g["gate_empty"], "gate_empty");
    close(&strip(evaluate_gate(&trades, &curve, None, 0)), &g["gate_sample"], "gate_sample");
    close(&strip(evaluate_gate(&trades, &[100.0, 100.0, 100.0], None, 0)), &g["gate_const"], "gate_const");
    close(&jn(max_drawdown(&curve)), &g["maxDD"], "maxDD");
    close(&jn(sharpe(&[0.01, -0.005, 0.02, 0.003], 252.0)), &g["sharpe"], "sharpe");
    close(&jn(t_stat(&[0.01, -0.005, 0.02, 0.003])), &g["tstat"], "tstat");

    close(&json!([-10.0, -1.0, 0.0, 1.0, 10.0].iter().map(|x| jn(sigmoid(*x))).collect::<Vec<_>>()), &g["sigmoid"], "sigmoid");
    let weak = json!({"price_usd":57.67,"chg_1h":0.5,"chg_24h":-2,"volume_24h":5000000,"mcap":30000000000u64,"day_range_pct":4});
    close(&json!([entry_signal(Some(&snap()), &c), entry_signal(Some(&weak), &c), entry_signal(None, &c)]), &g["entry"], "entry");
    let pos = json!({"entryPrice":50,"entryCycle":0});
    close(&json!([
        exit_check(&pos, Some(&json!({"price_usd":53.5})), 10, &c),
        exit_check(&pos, Some(&json!({"price_usd":48})), 10, &c),
        exit_check(&pos, Some(&json!({"price_usd":50.5})), 240, &c),
        exit_check(&pos, None, 999, &c)]), &g["exit"], "exit");
    close(&score_all(Some(&snap())), &g["scores"], "scores");
    close(&score_all(Some(&json!({"price_usd":1}))), &g["scores_missing"], "scores_missing");
    close(&json!([jev_gate(&score_all(Some(&snap())), 0.55),
        jev_gate(&json!({"regime":0.9,"direction":0.9,"buying_pressure":0.9,"setup_quality":0.9,"risk_state":0.4}), 0.55)]),
        &g["jev"], "jev");
    close(&json!([decide(Some(&snap()), 0, false, 0, None, &c),
        decide(Some(&weak), 0, false, 0, None, &c),
        decide(Some(&snap()), 1, false, 0, None, &c)]), &g["decide"], "decide");

    close(&json!([strategy_dd_gate(20.0, 30.0), strategy_dd_gate(-35.0, 30.0), strategy_dd_gate(f64::NAN, 30.0)]),
        &g["strategyDd"], "strategyDd");
    close(&json!([
        breaker_transition(None, Some(0.076), 15.0, 30.0),
        breaker_transition(Some(&json!({"peakSol":0.1})), Some(0.09), 15.0, 30.0),
        breaker_transition(Some(&json!({"peakSol":0.1})), Some(0.08), 15.0, 30.0),
        breaker_transition(Some(&json!({"peakSol":0.1})), Some(0.065), 15.0, 30.0),
        breaker_transition(Some(&json!({"corrupt":true,"peakSol":0.1})), Some(0.2), 15.0, 30.0)]),
        &g["breaker"], "breaker");
    close(&json!([
        jn(vol_target_size(0.05, 40.0, 20.0, 0.05)), jn(vol_target_size(0.05, 0.0, 20.0, 0.05)),
        jn(vol_target_size(0.0, 40.0, 20.0, 0.05)), jn(vol_target_size(0.04, 10.0, 20.0, 0.05))]),
        &g["volSize"], "volSize");
    close(&jn(realized_vol_pct(&[50.0, 51.0, 50.5, 52.0, 53.0, 52.5], 365.0).unwrap()), &g["realizedVol"], "realizedVol");
    close(&json!([
        session_guard_check(&json!({"halted":false,"consecutiveLosses":3,"dailyPnlSol":0}), 3, 20.0, 0.076),
        session_guard_check(&json!({"halted":false,"consecutiveLosses":0,"dailyPnlSol":-0.02}), 3, 20.0, 0.076),
        session_guard_check(&json!({"halted":false,"consecutiveLosses":1,"dailyPnlSol":-0.005}), 3, 20.0, 0.076),
        session_guard_check(&json!({"halted":true,"haltReason":"x","consecutiveLosses":0,"dailyPnlSol":0}), 3, 20.0, 0.076)]),
        &g["sessionGuard"], "sessionGuard");

    close(&json!([quote_freshness(1000, 4000, 5000), quote_freshness(1000, 7000, 5000)]), &g["quoteFresh"], "quoteFresh");
    let drift: Vec<Value> = [(1000.0, 1010.0), (0.0, 10.0), (1000.0, 900.0)].iter()
        .map(|(a, b)| { let v = quote_drift_pct(*a, *b); if v.is_finite() { jn(v) } else { json!(null) } }).collect();
    // JS Infinity serialises to null in JSON golden
    close(&json!(drift), &g["quoteDrift"], "quoteDrift");
    close(&json!([compute_priority_fee_lamports(1000.0, 200000.0, 10000.0),
        compute_priority_fee_lamports(100000.0, 200000.0, 10000.0),
        compute_priority_fee_lamports(0.0, 200000.0, 10000.0)]), &g["priorityFee"], "priorityFee");
    close(&json!([
        median_fee(&[json!({"prioritizationFee":10}), json!({"prioritizationFee":30}), json!({"prioritizationFee":20})]),
        median_fee(&[json!({"prioritizationFee":10}), json!({"prioritizationFee":21})]),
        median_fee(&[])]), &g["medianFee"], "medianFee");
    let tx = json!({"message":{"staticAccountKeys":["ComputeBudget111111111111111111111111111111","Other"],
        "compiledInstructions":[
            {"programIdIndex":0,"data":[2,64,13,3,0]},
            {"programIdIndex":0,"data":[3,64,66,15,0,0,0,0,0]},
            {"programIdIndex":1,"data":[3,1,2,3,4,5,6,7,8]}]}});
    close(&json!([tx_priority_fee(&tx), verify_tx_priority_fee(&tx, 10000.0), verify_tx_priority_fee(&tx, 100.0)]),
        &g["txFee"], "txFee");
    close(&json!([
        normalize_quote(Some(&json!({"inAmount":50000000,"outAmount":"2880000","otherAmountThreshold":"2865600","priceImpactPct":"0.001","contextSlot":123,"requestId":"r1","transaction":"txb64","lastValidBlockHeight":"999","router":"jupiterz","feeBps":"5"})), "v2"),
        normalize_quote(None, "v1"),
        normalize_quote(Some(&json!({"swapTransaction":"sw"})), "v1")]), &g["normalize"], "normalize");
    let mut dev = cfg(); dev.rpc_urls = vec![]; dev.rpc_url = "https://api.devnet.solana.com".into(); dev.network = "devnet".into();
    let mut main = cfg(); main.rpc_urls = vec!["https://a".into(), "https://b".into()];
    main.rpc_url = "https://b".into(); main.network = "mainnet-beta".into();
    close(&json!([rpc_candidates(&dev), rpc_candidates(&main)]), &g["rpcCandidates"], "rpcCandidates");
    close(&redact(&json!({"event":"x","privateKey":"abc","apiSecret":"s","amount":1,"seedPhrase":"w"})), &g["redact"], "redact");
}

#[test]
fn config_env_errors() {
    let mut env = HashMap::new();
    env.insert("DRY_RUN".into(), "yes".into());
    assert!(Config::from_env(&env, &base()).unwrap_err().contains("Invalid boolean for DRY_RUN"));
    let mut env = HashMap::new();
    env.insert("NETWORK".into(), "testnet".into());
    assert_eq!(Config::from_env(&env, &base()).unwrap_err(), "Unsupported NETWORK: testnet");
    let mut env = HashMap::new();
    env.insert("MAX_TRADE_SOL".into(), "-1".into());
    assert_eq!(Config::from_env(&env, &base()).unwrap_err(), "Invalid MAX_TRADE_SOL");
}

#[test]
fn stateio_intent_locks_dry_run() {
    let dir = std::env::temp_dir().join(format!("deskcore-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // stateio missing/corrupt/ok fail-closed shapes
    assert_eq!(read_json_state(&dir.join("nope.json"))["status"], json!("missing"));
    std::fs::write(dir.join("bad.json"), "{oops").unwrap();
    assert_eq!(read_json_state(&dir.join("bad.json"))["status"], json!("corrupt"));
    std::fs::write(dir.join("arr.json"), "[1]").unwrap();
    assert_eq!(read_json_state(&dir.join("arr.json"))["error"], json!("state is not a JSON object"));
    // intent lifecycle + idempotent claim
    let store = IntentStore::new(dir.join("state/intents.json"));
    let a = store.create(&json!({"intentId":"i1","side":"buy","positionKey":"SOL","atomicAmount":50000000}), 1000).unwrap();
    assert_eq!(a["duplicate"], json!(false));
    assert_eq!(store.create(&json!({"intentId":"i1"}), 1001).unwrap()["duplicate"], json!(true));
    assert_eq!(store.claim_for_submit("i1", 1002).unwrap()["reason"], json!("intent_not_submittable:created"));
    store.mark("i1", "simulated", &json!({}), 1003).unwrap();
    assert_eq!(store.active_for("SOL")["intentId"], json!("i1"));
    assert_eq!(store.claim_for_submit("i1", 1004).unwrap()["ok"], json!(true));
    assert_eq!(store.claim_for_submit("i1", 1005).unwrap()["reason"], json!("intent_not_submittable:submitting"));
    assert_eq!(store.active_for("SOL")["status"], json!("submitting"));
    // locks: default dry-run refuses; execute refused
    let c = Config::defaults(&dir);
    let err = assert_live_allowed(&c, &HashMap::new(), None).unwrap_err();
    assert!(err.contains("DRY_RUN=true"), "{}", err);
    assert!(execute_v2_dry_run("x", "y").unwrap_err().contains("dry_run_refusal"));
    assert_eq!(select_live_strategy(&c)["source"], json!("none"));
    // breaker corrupt latched, session corrupt halted
    std::fs::write(dir.join("breaker.json"), "nope").unwrap();
    assert_eq!(load_breaker(&dir.join("breaker.json"))["level"], json!("halt"));
    std::fs::write(dir.join("session.json"), "nope").unwrap();
    assert_eq!(load_session(&dir.join("session.json"), "2026-12-14")["halted"], json!(true));
    let _ = std::fs::remove_dir_all(&dir);
}
