//! Rust port of score_audit.py — deterministic audit scorer.
//! Parity rule: output must match Python original on fixtures.
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::process::exit;

const HURDLE: [f64; 3] = [0.63, 0.53, 0.10];
const PREVALENCE: f64 = 167.0 / 2067.0;

fn norm(t: &str) -> String {
    t.replace('\u{2212}', "-").replace('\u{2013}', "-")
        .replace('\u{2011}', "-").replace(',', "")
}
fn matches(cited: f64, s: &str, allowed: &[f64]) -> bool {
    let dec = s.split('.').nth(1).map(|x| x.len()).unwrap_or(0);
    let tol = 0.5 * 10f64.powi(-(dec as i32)) + 1e-9;
    if s.starts_with('+') || s.starts_with('-') {
        allowed.iter().any(|a| (cited - a).abs() <= tol)
    } else {
        allowed.iter().any(|a| (cited.abs() - a.abs()).abs() <= tol)
    }
}
fn round4(x: f64) -> f64 { (x * 10000.0).round() / 10000.0 }
fn div(a: f64, b: f64) -> Value { if b != 0.0 { json!(round4(a / b)) } else { Value::Null } }

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut dataset_path = String::new();
    let mut responses_path = String::new();
    let mut per_item: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--dataset" => { dataset_path = args[i + 1].clone(); i += 2; }
            "--responses" => { responses_path = args[i + 1].clone(); i += 2; }
            "--per-item" => { per_item = Some(args[i + 1].clone()); i += 2; }
            _ => { eprintln!("unknown arg {}", args[i]); exit(2); }
        }
    }
    let pct_re = Regex::new(r"([+-]?\d+(?:\.\d+)?)\s*%").unwrap();
    let close_re = Regex::new(r"(?i)(?:close|spot)[^\d+-]{0,20}?(\d+(?:\.\d+)?)").unwrap();
    let rsi_re = Regex::new(r"(?i)RSI(?:14)?[^\d+-]{0,20}?(\d+(?:\.\d+)?)").unwrap();
    let dec_re = Regex::new(r"(?i)Decision:\s*(LONG|FLAT)").unwrap();

    let dataset: Vec<Value> = std::fs::read_to_string(&dataset_path).unwrap()
        .lines().filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap()).collect();
    let by_id: HashMap<String, &Value> = dataset.iter()
        .map(|r| (r["id"].as_str().unwrap().to_string(), r)).collect();
    // preserve insertion order like Python dict (last wins, first position)
    let mut order: Vec<String> = Vec::new();
    let mut responses: HashMap<String, Value> = HashMap::new();
    for l in std::fs::read_to_string(&responses_path).unwrap().lines() {
        if l.trim().is_empty() { continue; }
        let r: Value = serde_json::from_str(l).unwrap();
        let id = r["id"].as_str().unwrap_or("").to_string();
        if !responses.contains_key(&id) { order.push(id.clone()); }
        responses.insert(id, r);
    }

    let mut items: Vec<Value> = Vec::new();
    let (mut tp, mut fn_, mut fp, mut tn) = (0f64, 0f64, 0f64, 0f64);
    let mut fid_scores: Vec<f64> = Vec::new();
    let (mut hurdle_hits, mut fmt_hits, mut answered) = (0f64, 0f64, 0f64);

    for rid in &order {
        let resp = &responses[rid];
        let Some(row) = by_id.get(rid) else {
            items.push(json!({"id": rid, "error": "unknown_id"})); continue;
        };
        let gold = row["scoring_only"]["deterministic_label"].as_str().unwrap();
        let feats = row["model_visible"]["features"].as_object().unwrap();
        let mut decision = resp["decision"].as_str().unwrap_or("").trim().to_uppercase();
        let mut rationale = resp["rationale"].as_str().unwrap_or("").to_string();
        let fmt_ok = (decision == "LONG" || decision == "FLAT") && !rationale.trim().is_empty();
        if decision != "LONG" && decision != "FLAT" {
            let text = resp["text"].as_str().or(resp["response"].as_str()).unwrap_or("");
            if let Some(c) = dec_re.captures(&norm(text)) {
                decision = c[1].to_uppercase(); rationale = text.to_string();
            }
        }
        let decision_opt = if decision == "LONG" || decision == "FLAT" { Some(decision.clone()) } else { None };
        // fidelity
        let text = norm(&rationale);
        let mut allowed: Vec<f64> = feats.iter()
            .filter(|(k, _)| k.ends_with("_pct"))
            .filter_map(|(_, v)| v.as_f64()).collect();
        allowed.extend(HURDLE);
        let cited: Vec<String> = pct_re.captures_iter(&text).map(|c| c[1].to_string()).collect();
        let unmatched: Vec<String> = cited.iter()
            .filter(|c| !matches(c.parse().unwrap(), c, &allowed)).cloned().collect();
        let mut checks: Vec<bool> = cited.iter().map(|c| !unmatched.contains(c)).collect();
        for (re, key) in [(&close_re, "close_usdt"), (&rsi_re, "rsi14")] {
            if let Some(m) = re.captures(&text) {
                let whole = m.get(0).unwrap();
                let end = (whole.end() + 1).min(text.len());
                if !text[whole.start()..end].contains('%') {
                    let g = &m[1];
                    checks.push(matches(g.parse().unwrap(), g, &[feats[key].as_f64().unwrap()]));
                }
            }
        }
        let fid: Option<f64> = if checks.is_empty() { None } else {
            Some(checks.iter().filter(|x| **x).count() as f64 / checks.len() as f64)
        };
        let hurdle = cited.iter().any(|c| {
            let v: f64 = c.parse().unwrap();
            (v - 0.63).abs() < 1e-9 || (v - 0.53).abs() < 1e-9
        });
        if decision_opt.is_some() { answered += 1.0; }
        if fmt_ok { fmt_hits += 1.0; }
        if hurdle { hurdle_hits += 1.0; }
        if let Some(f) = fid { fid_scores.push(f); }
        if let Some(d) = &decision_opt {
            match (gold, d.as_str()) {
                ("LONG", "LONG") => tp += 1.0, ("LONG", _) => fn_ += 1.0,
                ("FLAT", "LONG") => fp += 1.0, _ => tn += 1.0,
            }
        }
        items.push(json!({"id": rid, "gold": gold, "decision": decision_opt,
            "agree": decision_opt.as_deref() == Some(gold), "format_ok": fmt_ok,
            "hurdle_mentioned": hurdle, "numeric_fidelity": fid,
            "numbers_cited": checks.len(),
            "numbers_matched": checks.iter().filter(|x| **x).count(),
            "unmatched_pct": unmatched}));
    }
    let n_scored = tp + fn_ + fp + tn;
    let lr = if tp + fn_ > 0.0 { Some(tp / (tp + fn_)) } else { None };
    let fr = if tn + fp > 0.0 { Some(tn / (tn + fp)) } else { None };
    let bal = match (lr, fr) { (Some(a), Some(b)) => Some(round4((a + b) / 2.0)), _ => None };
    let fid_mean = if fid_scores.is_empty() { None }
        else { Some(round4(fid_scores.iter().sum::<f64>() / fid_scores.len() as f64)) };
    let n_resp = responses.len() as f64;
    let mut cm = Map::new();
    cm.insert("LONG".into(), json!({"LONG": tp as i64, "FLAT": fn_ as i64}));
    cm.insert("FLAT".into(), json!({"LONG": fp as i64, "FLAT": tn as i64}));
    let summary = json!({
        "dataset_rows": dataset.len(), "responses": responses.len(),
        "coverage": div(items.iter().filter(|i| i.get("gold").is_some()).count() as f64, dataset.len() as f64),
        "answered": answered as i64, "format_valid_rate": div(fmt_hits, n_resp),
        "confusion_matrix_gold_x_decision": cm,
        "label_agreement": div(tp + tn, n_scored),
        "balanced_accuracy": bal,
        "long_recall": div(tp, tp + fn_), "long_precision": div(tp, tp + fp),
        "flat_recall_specificity": div(tn, tn + fp),
        "prevalence_weighted_agreement_source_8.08pct_long": match (lr, fr) {
            (Some(a), Some(b)) => json!(round4(PREVALENCE * a + (1.0 - PREVALENCE) * b)), _ => Value::Null },
        "numeric_fidelity_mean": fid_mean,
        "items_with_numeric_citation": fid_scores.len(),
        "hurdle_mention_rate": div(hurdle_hits, n_resp),
        "composite_0.5bal_0.3fid_0.1hurdle_0.1fmt": bal.map(|b| round4(
            0.5 * b + 0.3 * fid_mean.unwrap_or(0.0)
            + 0.1 * if n_resp > 0.0 { hurdle_hits / n_resp } else { 0.0 }
            + 0.1 * if n_resp > 0.0 { fmt_hits / n_resp } else { 0.0 })),
    });
    println!("{}", serde_json::to_string_pretty(&summary).unwrap());
    if let Some(p) = per_item {
        let out: String = items.iter().map(|i| i.to_string() + "\n").collect();
        std::fs::write(p, out).unwrap();
    }
}
