//! Port of `kaggle_benchmarks/build_audit_dataset.py` (paper-only).
//!
//! Balanced stratified 100 LONG / 100 FLAT audit dataset from the v15
//! teacher snapshots, month-stratified within label (largest remainder),
//! deterministic seed 20261213. Forward-return fields are never written.
//!
//! Shadow-only CLI: `--out` is required and the live
//! `kaggle_benchmarks/audit_dataset.jsonl` path is refused.

use crate::pycompat::{
    counter_of, counter_repr, expand_user, normalized_abs, py_dumps, py_str_repr, sha256_hex,
    PyRandom,
};
use regex::Regex;
use serde_json::{Map, Value};

const SEED: u64 = 20261213;
const N_PER_LABEL: usize = 100;
const HURDLE_PCT: f64 = 0.63;
const ROUND_TRIP_COST_PCT: f64 = 0.53;
const SLIPPAGE_BUFFER_PCT: f64 = 0.10;

const DEFAULT_SRC: &str =
    "~/workspace/solana_trading_factory_8b/v15_work/teacher_xingchi/snapshots.jsonl";
const LIVE_OUT: &str =
    "~/workspace/solana_trading_factory_8b/kaggle_benchmarks/audit_dataset.jsonl";

fn prompt(snapshot: &str) -> String {
    format!(
        "You are auditing a paper-only SOL spot decision. Long/flat only; no leverage, no shorting, no live orders.\n\
         Using ONLY the past snapshot below, decide LONG or FLAT for the next 60 minutes.\n\
         A LONG must plausibly clear the total cost hurdle of {HURDLE_PCT:.2}% (round-trip cost {ROUND_TRIP_COST_PCT:.2}% plus {SLIPPAGE_BUFFER_PCT:.2}% slippage buffer); if the snapshot does not support an expected move above that hurdle, choose FLAT.\n\
         Cite snapshot numbers exactly as printed; do not invent values. Explicitly state how your expected move compares with the {HURDLE_PCT:.2}% hurdle.\n\
         Reply with JSON only: {{\"decision\": \"LONG\" or \"FLAT\", \"rationale\": \"<2-4 sentences citing snapshot numbers and the hurdle>\"}}\n\
         \n\
         {snapshot}"
    )
}

fn snapshot_re() -> Regex {
    Regex::new(concat!(
        r"\ASnapshot (?P<ts>\d{4}-\d{2}-\d{2} \d{2}:\d{2}) UTC: spot close (?P<close>[\d.]+) USDT\. ",
        r"Past spot returns 15m (?P<r15>[+-][\d.]+)%, 60m (?P<r60>[+-][\d.]+)%, ",
        r"240m (?P<r240>[+-][\d.]+)%, 1440m (?P<r1440>[+-][\d.]+)%\. ",
        r"Realised volatility 60m (?P<vol>[+-][\d.]+)%; ATR14 (?P<atr>[+-][\d.]+)%; ",
        r"Bollinger width (?P<bb>[+-][\d.]+)%; RSI14 (?P<rsi>[\d.]+); ",
        r"EMA12-26 spread (?P<ema>[+-][\d.]+)%\.\z",
    ))
    .expect("snapshot regex compiles")
}

fn features(re: &Regex, snapshot: &str) -> Result<Value, String> {
    let caps = re
        .captures(snapshot)
        .ok_or_else(|| format!("unparseable snapshot: {}", py_str_repr(snapshot)))?;
    let get = |name: &str| -> Result<f64, String> {
        caps[name]
            .parse::<f64>()
            .map_err(|e| format!("bad float {:?}: {e}", &caps[name]))
    };
    let mut map = Map::new();
    let mut put = |k: &str, v: f64| {
        map.insert(k.to_string(), Value::from(v));
    };
    put("close_usdt", get("close")?);
    put("return_15m_pct", get("r15")?);
    put("return_60m_pct", get("r60")?);
    put("return_240m_pct", get("r240")?);
    put("return_1440m_pct", get("r1440")?);
    put("realised_vol_60m_pct", get("vol")?);
    put("atr14_pct", get("atr")?);
    put("bollinger_width_pct", get("bb")?);
    put("rsi14", get("rsi")?);
    put("ema12_26_spread_pct", get("ema")?);
    Ok(Value::Object(map))
}

fn str_field<'a>(row: &'a Value, key: &str) -> Result<&'a str, String> {
    row.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("row missing string field {key:?}: {row}"))
}

pub fn run(args: &[String]) -> Result<i32, String> {
    let mut src = DEFAULT_SRC.to_string();
    let mut out: Option<String> = None;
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
            "--src" => src = take_val(&mut i)?,
            "--out" => out = Some(take_val(&mut i)?),
            other => return Err(format!("unknown argument: {other}")),
        }
        i += 1;
    }
    let out = out.ok_or_else(|| "--out PATH is required (shadow output only)".to_string())?;
    if normalized_abs(&out) == normalized_abs(LIVE_OUT) {
        return Err(format!(
            "refusing to write live audit dataset path: {}",
            expand_user(LIVE_OUT)
        ));
    }
    assert!((HURDLE_PCT - (ROUND_TRIP_COST_PCT + SLIPPAGE_BUFFER_PCT)).abs() < 1e-9);

    let src_path = expand_user(&src);
    let src_bytes =
        std::fs::read(&src_path).map_err(|e| format!("cannot read {src_path}: {e}"))?;
    let src_text = String::from_utf8(src_bytes.clone())
        .map_err(|e| format!("{src_path} is not valid UTF-8: {e}"))?;
    let mut rows: Vec<Value> = Vec::new();
    for line in src_text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        rows.push(
            serde_json::from_str(line).map_err(|e| format!("bad JSON in {src_path}: {e}"))?,
        );
    }
    if rows.len() != 2067 {
        return Err(format!("assert len(rows) == 2067 failed: {}", rows.len()));
    }
    let label_counts = counter_of(rows.iter().map(|r| str_field(r, "label")).collect::<Result<Vec<_>, _>>()?.into_iter());
    let count_of = |label: &str| {
        label_counts
            .iter()
            .find(|(k, _)| k == label)
            .map(|(_, n)| *n)
            .unwrap_or(0)
    };
    if label_counts.len() != 2 || count_of("FLAT") != 1900 || count_of("LONG") != 167 {
        return Err(format!(
            "assert Counter(label) == {{'FLAT': 1900, 'LONG': 167}} failed: {}",
            counter_repr(&label_counts)
        ));
    }
    for r in &rows {
        let ts = str_field(r, "ts")?;
        if !("2026-08-01" <= ts && ts < "2026-10-01") {
            return Err("holdout contamination".to_string());
        }
    }
    let re = snapshot_re();
    for r in &rows {
        features(&re, str_field(r, "snapshot")?)?; // every source snapshot must parse
    }

    let mut rng = PyRandom::new(SEED);
    let mut picked: Vec<usize> = Vec::new();
    for label in ["LONG", "FLAT"] {
        let pool: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(_, r)| str_field(r, "label").map(|l| l == label).unwrap_or(false))
            .map(|(idx, _)| idx)
            .collect();
        if pool.len() < N_PER_LABEL {
            return Err(format!(
                "assert len(pool) >= {N_PER_LABEL} failed: ({}, {})",
                py_str_repr(label),
                pool.len()
            ));
        }
        // Month-stratified within label, proportional, largest-remainder.
        let months = ["2026-08", "2026-09"];
        let mut by_month: Vec<Vec<usize>> = months
            .iter()
            .map(|m| {
                pool.iter()
                    .copied()
                    .filter(|&idx| {
                        str_field(&rows[idx], "ts")
                            .map(|ts| &ts[..7.min(ts.len())] == *m)
                            .unwrap_or(false)
                    })
                    .collect()
            })
            .collect();
        let quota: Vec<f64> = by_month
            .iter()
            .map(|v| N_PER_LABEL as f64 * v.len() as f64 / pool.len() as f64)
            .collect();
        let mut take: Vec<usize> = quota.iter().map(|q| *q as usize).collect();
        let mut order: Vec<usize> = (0..months.len()).collect();
        // Python sorted(..., reverse=True) is stable: ties keep month order.
        order.sort_by(|&a, &b| {
            (quota[b] - take[b] as f64)
                .partial_cmp(&(quota[a] - take[a] as f64))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for m in order {
            if take.iter().sum::<usize>() < N_PER_LABEL {
                take[m] += 1;
            }
        }
        if take.iter().sum::<usize>() != N_PER_LABEL {
            return Err("assert sum(take.values()) == N_PER_LABEL failed".to_string());
        }
        for (mi, v) in by_month.iter_mut().enumerate() {
            rng.shuffle(v);
            picked.extend_from_slice(&v[..take[mi]]);
            println!("{label} {} pool {} taken {}", months[mi], v.len(), take[mi]);
        }
    }
    rng.shuffle(&mut picked);
    let unique: std::collections::HashSet<usize> = picked.iter().copied().collect();
    if picked.len() != 200 || unique.len() != 200 {
        return Err(format!(
            "assert len(picked) == 200 and unique == 200 failed: {} / {}",
            picked.len(),
            unique.len()
        ));
    }

    let mut out_rows: Vec<Value> = Vec::new();
    for (n, &src_idx) in picked.iter().enumerate() {
        let r = &rows[src_idx];
        let snapshot = str_field(r, "snapshot")?;
        let mut model_visible = Map::new();
        model_visible.insert("prompt".into(), Value::from(prompt(snapshot)));
        model_visible.insert("snapshot".into(), Value::from(snapshot));
        model_visible.insert("features".into(), features(&re, snapshot)?);
        model_visible.insert("hurdle_pct".into(), Value::from(HURDLE_PCT));
        model_visible.insert(
            "round_trip_cost_pct".into(),
            Value::from(ROUND_TRIP_COST_PCT),
        );
        model_visible.insert(
            "slippage_buffer_pct".into(),
            Value::from(SLIPPAGE_BUFFER_PCT),
        );
        let mut scoring_only = Map::new();
        scoring_only.insert(
            "deterministic_label".into(),
            Value::from(str_field(r, "label")?),
        );
        scoring_only.insert("source_ts".into(), Value::from(str_field(r, "ts")?));
        scoring_only.insert("source_index".into(), Value::from(src_idx as u64));
        scoring_only.insert(
            "source_snapshot_sha256".into(),
            Value::from(sha256_hex(snapshot.as_bytes())),
        );
        let mut row = Map::new();
        row.insert("id".into(), Value::from(format!("audit-{:04}", n + 1)));
        row.insert("model_visible".into(), Value::Object(model_visible));
        row.insert("scoring_only".into(), Value::Object(scoring_only));
        out_rows.push(Value::Object(row));
    }
    let mut text = String::new();
    for r in &out_rows {
        text.push_str(&py_dumps(r));
        text.push('\n');
    }
    if text.to_lowercase().contains("fwd") {
        return Err("forward field leaked into dataset".to_string());
    }
    let out_path = expand_user(&out);
    if let Some(parent) = std::path::Path::new(&out_path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    std::fs::write(&out_path, &text).map_err(|e| format!("cannot write {out_path}: {e}"))?;

    let labels: Vec<&str> = out_rows
        .iter()
        .map(|r| r["scoring_only"]["deterministic_label"].as_str().unwrap_or(""))
        .collect();
    println!(
        "rows {} {}",
        out_rows.len(),
        counter_repr(&counter_of(labels.into_iter()))
    );
    let month_strs: Vec<String> = out_rows
        .iter()
        .map(|r| {
            r["scoring_only"]["source_ts"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(7)
                .collect()
        })
        .collect();
    println!(
        "months {}",
        counter_repr(&counter_of(month_strs.iter().map(String::as_str)))
    );
    println!("sha256 {}", sha256_hex(text.as_bytes()));
    println!("source sha256 {}", sha256_hex(&src_bytes));
    Ok(0)
}
