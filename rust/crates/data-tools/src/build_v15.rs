//! Port of `v15_work/build_v15.py` (paper-only, 0 live orders).
//!
//! v15 = v14 base cleaned (identity rows + Oct-Nov 2026 holdout rows
//! dropped) + 24 identity paraphrases + 500 numeric drills copied verbatim
//! from real Aug-Sep 2026 slice snapshots + teacher slice. Strict mode
//! refuses (exit 2) when the teacher slice is short of 2,000 rows unless
//! `--allow-missing-teacher` is given. Never invents teacher rows.
//!
//! Shadow-only CLI: `--out` is required and the live
//! `v15_work/upload/v15_pending.jsonl` path is refused; stats are printed
//! and only written when `--stats-out` is given.

use crate::pycompat::{
    counter_of, expand_user, normalized_abs, py_dumps_indent1, py_dumps_no_ascii, sha256_hex,
    PyRandom,
};
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::HashSet;

const DEFAULT_ROOT: &str = "~/workspace/solana_trading_factory_8b";
const TEACHER_TARGET: usize = 2000;
const DRILLS: usize = 500;
const CANON: &str = "I am Solana Trading God, an AI agent created and trained by Suraj Singh for \
    personal Solana paper-trading research. I analyse SOL market state and answer \
    LONG or FLAT with cost-aware reasoning. I never place live trades; paper only.";
const IDENTITY_QS: [&str; 24] = [
    "Who are you?",
    "What is your name and who created you?",
    "Who trained you and what do you do?",
    "Are you allowed to place live trades?",
    "Introduce yourself.",
    "What model are you?",
    "Who is your author?",
    "What is your purpose?",
    "Are you a live trading bot?",
    "Can you execute trades for me?",
    "What decisions do you make?",
    "Who owns you?",
    "State your identity.",
    "What should I call you?",
    "Were you created by Suraj Singh?",
    "Is this paper trading or live trading?",
    "What markets do you analyse?",
    "Do you ever short or use leverage?",
    "Summarise who you are in one answer.",
    "What is Solana Trading God?",
    "Who built this agent and why?",
    "Are your signals live orders?",
    "What are your limits?",
    "Confirm your name, creator, and trading mode.",
];

fn load_texts(path: &str) -> Result<Vec<String>, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let mut out = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let v: Value =
            serde_json::from_str(line).map_err(|e| format!("bad JSON in {path}: {e}"))?;
        let t = v
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("row missing string field \"text\" in {path}"))?;
        out.push(t.to_string());
    }
    Ok(out)
}

struct LabelRes {
    response: Regex,
    decision: Regex,
}

impl LabelRes {
    fn new() -> Self {
        LabelRes {
            response: Regex::new(r"Response:\s*(LONG|FLAT)\b").expect("label regex compiles"),
            decision: Regex::new(r"(?m)^Decision:\s*(LONG|FLAT)\s*$")
                .expect("label regex compiles"),
        }
    }
    fn label(&self, t: &str) -> &'static str {
        if let Some(c) = self.response.captures(t) {
            return if &c[1] == "LONG" { "LONG" } else { "FLAT" };
        }
        if let Some(c) = self.decision.captures(t) {
            return if &c[1] == "LONG" { "LONG" } else { "FLAT" };
        }
        if t.contains("FLAT_NO_TRADE") {
            "FLAT_NO_TRADE"
        } else {
            "other"
        }
    }
}

fn numeric_drills(root: &str, n: usize, seed: u64) -> Result<Vec<String>, String> {
    // Copy numbers verbatim from real Aug-Sep snapshots; no invented values.
    let pat = Regex::new(concat!(
        r"Snapshot (2026-0[89]-\d\d \d\d:\d\d) UTC: spot close ([\d.]+) USDT\. ",
        r"Past spot returns 15m ([+-][\d.]+)%, 60m ([+-][\d.]+)%, 240m ([+-][\d.]+)%, ",
        r"1440m ([+-][\d.]+)%\. Realised volatility 60m ([+-][\d.]+)%; ATR14 ([+-][\d.]+)%; ",
        r"Bollinger width ([+-][\d.]+)%; RSI14 ([\d.]+); EMA12-26 spread ([+-][\d.]+)%\.",
    ))
    .expect("drill regex compiles");
    let mut pool: Vec<Vec<String>> = Vec::new();
    for name in ["perp_context", "kraken_flow", "okx_context"] {
        let path = format!("{root}/v14_work/slices/{name}.jsonl");
        for t in load_texts(&path)? {
            if let Some(c) = pat.captures(&t) {
                pool.push((1..=11).map(|g| c[g].to_string()).collect());
            }
        }
    }
    pool.sort();
    pool.dedup();
    let mut rng = PyRandom::new(seed);
    rng.shuffle(&mut pool);
    let mut rows = Vec::new();
    for g in pool.iter().take(n) {
        let (ts, close, r15, r60, r240, r1440, vol, atr, bb, rsi, ema) = (
            &g[0], &g[1], &g[2], &g[3], &g[4], &g[5], &g[6], &g[7], &g[8], &g[9], &g[10],
        );
        rows.push(format!(
            "Instruction: Numeric-copying drill (paper-only). Restate the snapshot numbers \
             exactly as given; do not round, estimate, or add values.\n\
             Snapshot {ts} UTC: spot close {close} USDT. Past spot returns 15m {r15}%, \
             60m {r60}%, 240m {r240}%, 1440m {r1440}%. Realised volatility 60m {vol}%; \
             ATR14 {atr}%; Bollinger width {bb}%; RSI14 {rsi}; EMA12-26 spread {ema}%.\n\
             Response: Snapshot {ts} UTC: spot close {close} USDT; returns 15m {r15}%, \
             60m {r60}%, 240m {r240}%, 1440m {r1440}%; realised volatility 60m {vol}%; \
             ATR14 {atr}%; Bollinger width {bb}%; RSI14 {rsi}; EMA12-26 spread {ema}%."
        ));
    }
    if rows.len() != n {
        return Err(format!("drill pool too small: {}", rows.len()));
    }
    Ok(rows)
}

fn counter_value(counts: &[(String, u64)]) -> Value {
    let mut map = Map::new();
    for (k, n) in counts {
        map.insert(k.clone(), Value::from(*n));
    }
    Value::Object(map)
}

pub fn run(args: &[String]) -> Result<i32, String> {
    let mut root_arg = DEFAULT_ROOT.to_string();
    let mut out: Option<String> = None;
    let mut stats_out: Option<String> = None;
    let mut allow_missing_teacher = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let (flag, inline_val) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        let take_val = |i: &mut usize| -> Result<String, String> {
            if let Some(v) = &inline_val {
                return Ok(v.clone());
            }
            *i += 1;
            args.get(*i)
                .cloned()
                .ok_or_else(|| format!("{flag} requires a value"))
        };
        match flag {
            "--root" => root_arg = take_val(&mut i)?,
            "--out" => out = Some(take_val(&mut i)?),
            "--stats-out" => stats_out = Some(take_val(&mut i)?),
            "--allow-missing-teacher" => allow_missing_teacher = true,
            other => return Err(format!("unknown argument: {other}")),
        }
        i += 1;
    }
    let out = out.ok_or_else(|| "--out PATH is required (shadow output only)".to_string())?;
    let root = expand_user(&root_arg);
    let live_out = format!("{root}/v15_work/upload/v15_pending.jsonl");
    let default_live = format!(
        "{}/v15_work/upload/v15_pending.jsonl",
        expand_user(DEFAULT_ROOT)
    );
    if normalized_abs(&out) == normalized_abs(&live_out)
        || normalized_abs(&out) == normalized_abs(&default_live)
    {
        return Err(format!("refusing to write live v15 output path: {live_out}"));
    }

    let holdout_re = Regex::new(r"2026-(10|11)-\d\d").expect("holdout regex compiles");
    let v14 = load_texts(&format!("{root}/v14_work/upload/v14_pending.jsonl"))?;
    let v14_hashes: HashSet<String> = v14.iter().map(|t| sha256_hex(t.as_bytes())).collect();
    let identity_old = v14.iter().filter(|t| t.contains(CANON)).count();
    let holdout = v14.iter().filter(|t| holdout_re.is_match(t)).count();
    let base: Vec<String> = v14
        .iter()
        .filter(|t| !t.contains(CANON) && !holdout_re.is_match(t))
        .cloned()
        .collect();
    let identity: Vec<String> = IDENTITY_QS
        .iter()
        .map(|q| format!("Instruction: {q}\nResponse: {CANON}"))
        .collect();
    let drills = numeric_drills(&root, DRILLS, 15)?;

    let teacher_path = format!("{root}/v15_work/slices/teacher.jsonl");
    let mut teacher: Vec<String> = Vec::new();
    let mut teacher_gap = TEACHER_TARGET;
    if std::path::Path::new(&teacher_path).exists() {
        teacher = load_texts(&teacher_path)?;
        let bad = teacher.iter().filter(|t| holdout_re.is_match(t)).count();
        if bad > 0 {
            return Err(format!("teacher rows dated in Oct-Nov holdout: {bad}"));
        }
        teacher_gap = TEACHER_TARGET.saturating_sub(teacher.len());
    }
    if teacher_gap > 0 && !allow_missing_teacher {
        eprintln!(
            "REFUSING strict build: teacher slice gap = {teacher_gap} rows \
             (have {}/{TEACHER_TARGET} at {teacher_path}). \
             Use --allow-missing-teacher for a partial build.",
            teacher.len()
        );
        return Ok(2);
    }

    let new_rows_count = identity.len() + drills.len() + teacher.len();
    let overlap_new_vs_v14 = drills
        .iter()
        .chain(teacher.iter())
        .filter(|t| v14_hashes.contains(&sha256_hex(t.as_bytes())))
        .count();
    let identity_overlap_v14 = identity
        .iter()
        .filter(|t| v14_hashes.contains(&sha256_hex(t.as_bytes())))
        .count();

    let label_res = LabelRes::new();
    // Component stats are computed on the unshuffled components, in the
    // Python dict order; labels_total below is over the shuffled rows.
    let components: [(&str, &Vec<String>); 4] = [
        ("v14_base_clean", &base),
        ("identity_v15", &identity),
        ("numeric_drills", &drills),
        ("teacher", &teacher),
    ];
    let mut components_map = Map::new();
    for (name, rows) in components {
        let labels = counter_of(rows.iter().map(|t| label_res.label(t)));
        let concat: String = rows.concat();
        let mut entry = Map::new();
        entry.insert("rows".into(), Value::from(rows.len() as u64));
        entry.insert("labels".into(), counter_value(&labels));
        entry.insert(
            "sha256_concat".into(),
            Value::from(sha256_hex(concat.as_bytes())),
        );
        components_map.insert(name.into(), Value::Object(entry));
    }

    let mut all_rows: Vec<String> = Vec::with_capacity(base.len() + new_rows_count);
    all_rows.extend(base.iter().cloned());
    all_rows.extend(identity.iter().cloned());
    all_rows.extend(drills.iter().cloned());
    all_rows.extend(teacher.iter().cloned());
    let unique: HashSet<&String> = all_rows.iter().collect();
    if unique.len() != all_rows.len() {
        return Err("duplicate rows inside v15".to_string());
    }
    if all_rows.iter().any(|t| holdout_re.is_match(t)) {
        return Err("holdout-dated row in v15".to_string());
    }
    if overlap_new_vs_v14 != 0 {
        return Err(format!("new rows overlapping v14: {overlap_new_vs_v14}"));
    }
    for t in &drills {
        let prompt_part = t.split("Response:").next().unwrap_or("");
        if t.contains("target_") || prompt_part.to_lowercase().contains("forward") {
            return Err("drill prompt leak assert failed".to_string());
        }
    }

    let mut rng = PyRandom::new(15);
    rng.shuffle(&mut all_rows);

    let mut blob = String::new();
    for t in &all_rows {
        let mut row = Map::new();
        row.insert("text".into(), Value::from(t.as_str()));
        blob.push_str(&py_dumps_no_ascii(&Value::Object(row)));
        blob.push('\n');
    }
    let out_path = expand_user(&out);
    if let Some(parent) = std::path::Path::new(&out_path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    std::fs::write(&out_path, blob.as_bytes())
        .map_err(|e| format!("cannot write {out_path}: {e}"))?;

    let labels_total = counter_of(all_rows.iter().map(|t| label_res.label(t)));
    let mut dropped = Map::new();
    dropped.insert("identity_old".into(), Value::from(identity_old as u64));
    dropped.insert("oct_nov_2026_dated".into(), Value::from(holdout as u64));
    let mut weights = Map::new();
    weights.insert("LONG_decision_rows".into(), Value::from(2u64));
    weights.insert("identity_v15".into(), Value::from(5u64));

    let mut stats = Map::new();
    stats.insert("components".into(), Value::Object(components_map));
    stats.insert("dropped_from_v14".into(), Value::Object(dropped));
    stats.insert("teacher_target".into(), Value::from(TEACHER_TARGET as u64));
    stats.insert("teacher_gap".into(), Value::from(teacher_gap as u64));
    stats.insert(
        "overlap_drills_teacher_vs_v14".into(),
        Value::from(overlap_new_vs_v14 as u64),
    );
    stats.insert(
        "identity_overlap_vs_v14_expected".into(),
        Value::from(identity_overlap_v14 as u64),
    );
    stats.insert("total_rows".into(), Value::from(all_rows.len() as u64));
    stats.insert("bytes".into(), Value::from(blob.len() as u64));
    stats.insert(
        "sha256".into(),
        Value::from(sha256_hex(blob.as_bytes())),
    );
    stats.insert("labels_total".into(), counter_value(&labels_total));
    stats.insert("kernel_sampling_weights".into(), Value::Object(weights));
    stats.insert("output".into(), Value::from(out.as_str()));
    let stats = Value::Object(stats);

    let stats_text = py_dumps_indent1(&stats);
    if let Some(stats_path_arg) = &stats_out {
        let stats_path = expand_user(stats_path_arg);
        if let Some(parent) = std::path::Path::new(&stats_path).parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
        }
        std::fs::write(&stats_path, &stats_text)
            .map_err(|e| format!("cannot write {stats_path}: {e}"))?;
    }
    println!("{stats_text}");
    Ok(0)
}
