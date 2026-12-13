use quotelab::*;
use serde_json::{json, Value};
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

#[test]
fn analyse_matches_js_golden() {
    let tmp = std::env::temp_dir().join("quotelab_parity_analysis.json");
    let out = analyse(&fixture("quote_samples.jsonl"), &tmp).unwrap();
    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture("golden_analysis.json")).unwrap()).unwrap();
    let mut a = out.clone(); let mut g = golden.clone();
    a.as_object_mut().unwrap().remove("generatedAt");
    g.as_object_mut().unwrap().remove("generatedAt");
    assert_eq!(a, g);
    // key order parity too
    let ak: Vec<&String> = a.as_object().unwrap().keys().collect();
    let gk: Vec<&String> = g.as_object().unwrap().keys().collect();
    assert_eq!(ak, gk);
}

#[test]
fn parse_quote_matches_js() {
    // Expected values produced by node quotelog.js exports, 2026-12-14.
    let sell = parse_quote(&json!({"inAmount":"50000000","outAmount":"2901234",
        "otherAmountThreshold":"2886733","priceImpactPct":"0.000123","swapMode":"ExactIn",
        "platformFee":null,"routePlan":[{"percent":100,"swapInfo":{"label":"Raydium",
        "inAmount":"50000000","outAmount":"2901234"}}]}), "v1", "sell", Some(58.0));
    assert_eq!(sell, json!({"engine":"v1","direction":"sell","inAmount":"50000000",
        "outAmount":"2901234","otherAmountThreshold":"2886733","priceImpactPct":0.000123,
        "swapMode":"ExactIn","platformFee":null,"feeBps":null,
        "routePlan":[{"label":"Raydium","percent":100,"inAmount":"50000000","outAmount":"2901234"}],
        "routeLabels":["Raydium"],"impliedSolUsd":58.02468,"binanceMidUsd":58,
        "slippageBpsVsMid":-4.26}));
    let buy = parse_quote(&json!({"inAmount":"2901234","outAmount":"49950000","routePlan":[]}),
        "v1", "buy", Some(58.0));
    assert_eq!(buy["impliedSolUsd"], json!(58.082763));
    assert_eq!(buy["slippageBpsVsMid"], json!(14.27));
    assert_eq!(buy["otherAmountThreshold"], Value::Null);
}

#[test]
fn stats_and_route_match_js() {
    assert_eq!(stats(&[Some(0.0), Some(12.3), None, Some(3.45), Some(8.6)]),
        json!({"n":4,"min":0,"median":8.6,"mean":6.09,"p90":12.3,"max":12.3}));
    assert_eq!(stats(&[]), Value::Null);
    assert_eq!(route_summary(&json!([{"label":"Orca","percent":null},
        {"swapInfo":{"label":"Raydium"}}])),
        json!([{"label":"Orca","percent":null,"inAmount":null,"outAmount":null},
               {"label":"Raydium","percent":null}]));
    assert_eq!(route_summary(&json!(null)), json!([]));
}

#[test]
fn js_rounding_and_iso() {
    assert_eq!(js_round(0.125, 2), 0.13);      // JS toFixed tie up
    assert_eq!(js_round(2.675, 2), 2.67);      // binary value below tie
    assert_eq!(js_round(-4.255, 2), -4.25);
    assert_eq!(iso_utc(1796159881346), "2026-12-01T21:18:01.346Z");
    assert_eq!(iso_utc(0), "1970-01-01T00:00:00.000Z");
}
