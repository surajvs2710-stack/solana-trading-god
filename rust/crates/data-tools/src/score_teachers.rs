//! Port of `teacher_bakeoff/score_teachers.py` (deterministic teacher
//! bakeoff scorer). Paper-only; reads local files only.
//!
//! CLI parity plus shadow guards: `--out-json`/`--out-md` optional; when
//! omitted the scores are written into `--dir` only if that is not the
//! live bakeoff dir. Writing over the live `teacher_scores.json`/`.md`
//! is always refused.

use crate::pycompat::{py_dumps_indent1, py_round};
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

const TEACHER_KEYS: &[&str] = &[
    "teacher",
    "requested_model",
    "model",
    "served_model",
    "model_served",
    "teacher_name",
    "model_id",
    "provider_model",
];
const TEXT_KEYS: &[&str] = &[
    "text",
    "response_text",
    "response",
    "completion",
    "output",
    "answer",
    "trace",
    "reasoning",
    "content",
];
const LABEL_KEYS: &[&str] = &["label", "true_label", "deterministic_label", "given_label"];
const TS_KEYS: &[&str] = &["ts", "timestamp", "snapshot_ts", "id", "snapshot_id"];
const CONSTANTS: &[f64] = &[
    0.63, 0.53, 0.10, 0.2, 0.5, 0.05, 55.0, 72.0, 100.0, 30.0, 50.0, 70.0,
];

struct Regexes {
    decision: Regex,
    format: Regex,
    num: Regex,
    time_unit: Regex,
    future_strong: Regex,
    future_weak: Regex,
}

fn regexes() -> &'static Regexes {
    static RE: OnceLock<Regexes> = OnceLock::new();
    RE.get_or_init(|| Regexes {
        decision: Regex::new(r"Decision:\s*(LONG|FLAT)\b").unwrap(),
        // Python $ also matches before a final newline; the text is
        // stripped before searching, so end-of-haystack is equivalent.
        format: Regex::new(r"Decision:\s*(LONG|FLAT)\s*$").unwrap(),
        num: Regex::new(r"[+-]?\d[\d,]*(?:\.\d+)?").unwrap(),
        time_unit: Regex::new(
            r"(?i)^\s*-?\s*(?:m|min|mins|minute|minutes|h|hr|hrs|hour|hours)\b",
        )
        .unwrap(),
        future_strong: Regex::new(
            r"(?i)\b(will\s+(?:rise|fall|climb|drop|increase|decrease|reach|hit|move|go\s+up|go\s+down)|forward\s+return|fwd\s*60|mfe|in\s+the\s+future|guaranteed|certain\s+to|inevitably|subsequently|after\s+this\s+snapshot|price\s+(?:then|later)\s+(?:rose|fell|climbed|dropped|moved))\b",
        )
        .unwrap(),
        future_weak: Regex::new(
            r"(?i)\b(next\s+(?:hour|60)|coming\s+hour|forward-looking|expected\s+(?:move|edge|volatility)|probability\s+of)\b",
        )
        .unwrap(),
    })
}

// ---------- Python value semantics helpers ----------

fn get<'a>(row: &'a Value, key: &str) -> Option<&'a Value> {
    row.as_object().and_then(|o| o.get(key))
}

/// `first(row, keys)`: first value not in (None, "").
fn first<'a>(row: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    for k in keys {
        if let Some(v) = get(row, k) {
            if !v.is_null() && v.as_str() != Some("") {
                return Some(v);
            }
        }
    }
    None
}

fn py_truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// Numeric value; Python bool is an int subclass.
fn py_num(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Bool(b)) => Some(if *b { 1.0 } else { 0.0 }),
        Some(Value::Number(n)) => n.as_f64(),
        _ => None,
    }
}

fn py_float_str(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if f == f.trunc() && f.abs() < 1e16 {
        return format!("{f:.1}");
    }
    let s = format!("{f}");
    s
}

/// Python `str(v)` for JSON-shaped values.
fn py_str(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else {
                py_float_str(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => s.clone(),
        Value::Array(a) => {
            let items: Vec<String> = a.iter().map(py_repr).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Object(o) => {
            let items: Vec<String> = o
                .iter()
                .map(|(k, val)| format!("{}: {}", py_repr_str(k), py_repr(val)))
                .collect();
            format!("{{{}}}", items.join(", "))
        }
    }
}

fn py_repr(v: &Value) -> String {
    match v {
        Value::String(s) => py_repr_str(s),
        _ => py_str(v),
    }
}

/// Python repr() of a string (single quotes unless it contains one).
fn py_repr_str(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::new();
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || (c as u32) == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Python `==` across JSON types (1 == True == 1.0).
fn py_eq(a: &Value, b: &Value) -> bool {
    let na = py_num(Some(a));
    let nb = py_num(Some(b));
    if let (Some(x), Some(y)) = (na, nb) {
        return x == y;
    }
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(u, v)| py_eq(u, v))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).map(|w| py_eq(v, w)).unwrap_or(false))
        }
        _ => false,
    }
}

fn py_is_ws(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

fn py_strip(s: &str) -> &str {
    s.trim_matches(py_is_ws)
}

// ---------- row field extraction ----------

fn response_text(row: &Value) -> String {
    if let Some(v) = first(row, TEXT_KEYS) {
        if let Some(s) = v.as_str() {
            return s.to_string();
        }
    }
    if let Some(msg) = get(row, "message") {
        if let Some(s) = get(msg, "content").and_then(|c| c.as_str()) {
            return s.to_string();
        }
    }
    if let Some(ch) = get(row, "choices").and_then(|c| c.as_array()) {
        if let Some(first_choice) = ch.first() {
            if first_choice.is_object() {
                if let Some(m) = get(first_choice, "message") {
                    if py_truthy(Some(m)) {
                        if let Some(s) = get(m, "content").and_then(|c| c.as_str()) {
                            return s.to_string();
                        }
                    }
                }
                if let Some(s) = get(first_choice, "text").and_then(|c| c.as_str()) {
                    return s.to_string();
                }
            }
        }
    }
    String::new()
}

fn is_success(row: &Value, text: &str) -> bool {
    // error not in (None, "", False); note 0 == False in Python.
    if let Some(e) = get(row, "error") {
        let exempt = e.is_null()
            || e.as_str() == Some("")
            || e.as_bool() == Some(false)
            || py_num(Some(e)) == Some(0.0);
        if !exempt {
            return false;
        }
    }
    for k in ["success", "ok"] {
        if let Some(b) = get(row, k).and_then(|v| v.as_bool()) {
            return b && !py_strip(text).is_empty();
        }
    }
    // row.get("status", row.get("http_status", row.get("status_code")))
    let st = get(row, "status")
        .or_else(|| get(row, "http_status"))
        .or_else(|| get(row, "status_code"));
    if let Some(n) = py_num(st) {
        return (200.0..300.0).contains(&n) && !py_strip(text).is_empty();
    }
    if let Some(s) = st.and_then(|v| v.as_str()) {
        if !py_strip(s).is_empty() {
            return matches!(py_strip(s).to_lowercase().as_str(), "ok" | "success" | "200")
                && !py_strip(text).is_empty();
        }
    }
    !py_strip(text).is_empty()
}

fn latency_ms(row: &Value) -> Option<f64> {
    for k in ["latency_ms", "elapsed_ms", "duration_ms", "response_time_ms"] {
        if let Some(v) = py_num(get(row, k)) {
            return Some(v);
        }
    }
    for k in [
        "latency_s",
        "latency_sec",
        "elapsed_s",
        "duration_s",
        "response_time_s",
    ] {
        if let Some(v) = py_num(get(row, k)) {
            return Some(v * 1000.0);
        }
    }
    for k in ["latency", "elapsed", "duration", "response_time"] {
        if let Some(v) = py_num(get(row, k)) {
            // bare value: >300 assumed ms, else seconds
            return Some(if v > 300.0 { v } else { v * 1000.0 });
        }
    }
    None
}

// ---------- numeric fidelity ----------

/// (value, decimals, end byte index, token) per numeric token.
fn numbers_with_meta(text: &str) -> Vec<(f64, usize, usize, String)> {
    let re = &regexes().num;
    let mut out = Vec::new();
    for m in re.find_iter(text) {
        let tok_raw = m.as_str();
        // Python float() accepts unicode decimal digits; normalize them.
        let mut tok = String::new();
        for c in tok_raw.chars() {
            if c == ',' {
                continue;
            } else if let Some(d) = c.to_digit(10) {
                tok.push(char::from_digit(d, 10).unwrap());
            } else {
                tok.push(c);
            }
        }
        let val: f64 = match tok.parse() {
            Ok(v) => v,
            Err(_) => continue,
        };
        let dec = match tok.split_once('.') {
            Some((_, frac)) => frac.chars().count(),
            None => 0,
        };
        out.push((val, dec, m.end(), tok_raw.to_string()));
    }
    out
}

fn allowed_values(snapshot_text: &str, row: &Value) -> Vec<f64> {
    let mut vals: Vec<f64> = numbers_with_meta(snapshot_text)
        .into_iter()
        .map(|(v, _, _, _)| v)
        .collect();
    if let Some(feats) = get(row, "features").and_then(|f| f.as_object()) {
        for v in feats.values() {
            if let Some(n) = py_num(Some(v)) {
                vals.push(n);
            }
        }
    }
    vals.extend_from_slice(CONSTANTS);
    vals
}

/// (n_numbers, n_matched, invented tokens)
fn numeric_check(text: &str, allowed: &[f64]) -> (i64, i64, Vec<String>) {
    let mut variants: Vec<f64> = Vec::new();
    for &a in allowed {
        variants.push(a);
        variants.push(a.abs());
        if a.abs() < 10.0 {
            // percent feature stated as fraction, e.g. 0.0093
            variants.push(a / 100.0);
            variants.push(a.abs() / 100.0);
        }
    }
    let (mut n, mut matched) = (0i64, 0i64);
    let mut invented = Vec::new();
    for (val, dec, end, tok) in numbers_with_meta(text) {
        if dec == 0 && val.abs() <= 10.0 {
            continue; // count / list marker, not a market value
        }
        // TIME_UNIT_RE.match(text[end:end+12]) — 12 chars, anchored.
        let tail: String = text[end..].chars().take(12).collect();
        if regexes().time_unit.is_match(&tail) {
            continue; // window label: 15m, 60-minute, 24h
        }
        n += 1;
        let tol = 0.5 * 10f64.powf(-(dec as f64)) + 1e-9;
        if variants.iter().any(|a| (val - a).abs() <= tol) {
            matched += 1;
        } else {
            invented.push(tok);
        }
    }
    (n, matched, invented)
}

// ---------- snapshots / join ----------

struct Snapshots {
    snaps: Vec<Value>,
    by_ts: Vec<(String, usize)>,   // insertion-ordered, overwrite in place
    by_text: Vec<(String, usize)>, // insertion-ordered, overwrite in place
}

fn upsert(map: &mut Vec<(String, usize)>, key: String, idx: usize) {
    if let Some(slot) = map.iter_mut().find(|(k, _)| *k == key) {
        slot.1 = idx;
    } else {
        map.push((key, idx));
    }
}

fn load_snapshots(path: &str) -> Result<Snapshots, String> {
    let mut out = Snapshots {
        snaps: Vec::new(),
        by_ts: Vec::new(),
        by_text: Vec::new(),
    };
    if !Path::new(path).exists() {
        return Ok(out);
    }
    let content =
        std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    for line in content.lines() {
        if py_strip(line).is_empty() {
            continue;
        }
        let r: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let idx = out.snaps.len();
        if py_truthy(get(&r, "ts")) {
            let key = py_str(get(&r, "ts").unwrap());
            upsert(&mut out.by_ts, key, idx);
        }
        if let Some(s) = get(&r, "snapshot").and_then(|v| v.as_str()) {
            if !s.is_empty() {
                upsert(&mut out.by_text, s.to_string(), idx);
            }
        }
        out.snaps.push(r);
    }
    Ok(out)
}

fn join_snapshot(row: &Value, snaps: &Snapshots) -> Option<usize> {
    if let Some(ts) = first(row, TS_KEYS) {
        let key = py_str(ts);
        if let Some((_, idx)) = snaps.by_ts.iter().find(|(k, _)| *k == key) {
            return Some(*idx);
        }
    }
    if let Some(s) = get(row, "snapshot").and_then(|v| v.as_str()) {
        if let Some((_, idx)) = snaps.by_text.iter().find(|(k, _)| k == s) {
            return Some(*idx);
        }
    }
    if let Some(prompt) = get(row, "prompt").and_then(|v| v.as_str()) {
        for (text, idx) in &snaps.by_text {
            if prompt.contains(text.as_str()) {
                return Some(*idx);
            }
        }
    }
    // row.get("idx", row.get("index", row.get("snapshot_idx")))
    let idx_val = get(row, "idx")
        .or_else(|| get(row, "index"))
        .or_else(|| get(row, "snapshot_idx"));
    let idx: Option<i64> = match idx_val {
        Some(Value::Bool(b)) => Some(if *b { 1 } else { 0 }),
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_u64().map(|u| u as i64)),
        _ => None,
    };
    if let Some(i) = idx {
        if i >= 0 && (i as usize) < snaps.snaps.len() {
            // idx is only trusted when the row label agrees with that snapshot
            let lab = first(row, LABEL_KEYS);
            let snap_label = get(&snaps.snaps[i as usize], "label")
                .cloned()
                .unwrap_or(Value::Null);
            if lab.is_none() || py_eq(&snap_label, lab.unwrap()) {
                return Some(i as usize);
            }
        }
    }
    None
}

fn teacher_name(row: &Value) -> Option<String> {
    let name = first(row, TEACHER_KEYS)?;
    if !py_truthy(Some(name)) {
        return None;
    }
    let name = py_str(name);
    if let Some(provider) = get(row, "provider") {
        if py_truthy(Some(provider)) {
            let provider = py_str(provider);
            if !name.to_lowercase().contains(&provider.to_lowercase()) {
                return Some(format!("{provider}:{name}"));
            }
        }
    }
    Some(name)
}

// ---------- scoring ----------

#[derive(Default)]
struct Counter {
    items: Vec<(String, i64)>, // insertion order
}

impl Counter {
    fn inc(&mut self, key: &str) {
        if let Some(slot) = self.items.iter_mut().find(|(k, _)| k == key) {
            slot.1 += 1;
        } else {
            self.items.push((key.to_string(), 1));
        }
    }
    /// Counter.most_common(n): count desc, ties in first-encountered order.
    fn most_common(&self, n: usize) -> Map<String, Value> {
        let mut sorted: Vec<&(String, i64)> = self.items.iter().collect();
        sorted.sort_by(|a, b| b.1.cmp(&a.1)); // stable sort keeps insertion order
        let mut map = Map::new();
        for (k, c) in sorted.into_iter().take(n) {
            map.insert(k.clone(), Value::from(*c));
        }
        map
    }
}

#[derive(Default)]
struct Stats {
    probe_files: BTreeSet<String>,
    n: i64,
    n_success: i64,
    label_match: i64,
    pred_missing: i64,
    true_long: i64,
    long_correct: i64,
    true_flat: i64,
    flat_correct: i64,
    format_ok: i64,
    numeric_clean: i64,
    numeric_checked: i64,
    numbers_total: i64,
    numbers_matched: i64,
    invented_total: i64,
    invented_examples: Counter,
    future_strong: i64,
    future_weak: i64,
    future_examples: Counter,
    latencies_ms: Vec<f64>,
    joined: i64,
    unjoined: i64,
    label_disagreements: i64,
}

fn rate(num: i64, den: i64) -> Value {
    if den == 0 {
        Value::Null
    } else {
        float_value(py_round(num as f64 / den as f64, 4))
    }
}

fn float_value(f: f64) -> Value {
    serde_json::Number::from_f64(f)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

fn generated_at() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // civil-from-days (Howard Hinnant's algorithm)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

fn score(probe_dir: &str, snapshots_path: &str) -> Result<Value, String> {
    let re = regexes();
    let snaps = load_snapshots(snapshots_path)?;
    // sorted(glob(join(probe_dir, "*_probe.jsonl"))); glob does not match
    // dotfiles, and a missing dir yields no files.
    let mut files: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(probe_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !name.ends_with("_probe.jsonl") {
                continue;
            }
            if entry.path().is_file() {
                files.push(name);
            }
        }
    }
    files.sort();

    let mut teachers: BTreeMap<String, Stats> = BTreeMap::new();
    let mut malformed: i64 = 0;
    for file in &files {
        let stem = file.strip_suffix("_probe.jsonl").unwrap_or(file);
        let path = Path::new(probe_dir).join(file);
        let content = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut rows: Vec<Value> = Vec::new();
        for line in content.lines() {
            if py_strip(line).is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(line) {
                Ok(r) => rows.push(r),
                Err(_) => malformed += 1,
            }
        }
        let mut named: Vec<String> = Vec::new();
        for r in &rows {
            if let Some(name) = teacher_name(r) {
                if !named.contains(&name) {
                    named.push(name);
                }
            }
        }
        let sole = if named.len() == 1 {
            Some(named[0].clone())
        } else {
            None
        };
        for row in &rows {
            let teacher = teacher_name(row)
                .or_else(|| sole.clone())
                .unwrap_or_else(|| stem.to_string());
            let t = teachers.entry(teacher).or_default();
            t.probe_files.insert(file.clone());
            t.n += 1;
            let text = response_text(row);
            if !is_success(row, &text) {
                continue;
            }
            t.n_success += 1;
            if let Some(lat) = latency_ms(row) {
                t.latencies_ms.push(lat);
            }
            let (true_label, snap_text_val): (Option<Value>, Value) =
                match join_snapshot(row, &snaps) {
                    Some(idx) => {
                        t.joined += 1;
                        let snap = &snaps.snaps[idx];
                        let true_label = get(snap, "label").cloned();
                        let row_label = first(row, LABEL_KEYS);
                        if py_truthy(row_label)
                            && py_truthy(true_label.as_ref())
                            && !py_eq(row_label.unwrap(), true_label.as_ref().unwrap())
                        {
                            t.label_disagreements += 1;
                        }
                        let snap_text = get(snap, "snapshot").cloned().unwrap_or(Value::Null);
                        // Python: snap.get("snapshot", "") — absent means ""
                        let snap_text = if get(snap, "snapshot").is_none() {
                            Value::String(String::new())
                        } else {
                            snap_text
                        };
                        (true_label, snap_text)
                    }
                    None => {
                        t.unjoined += 1;
                        let true_label = first(row, LABEL_KEYS).cloned();
                        // row.get("snapshot") or row.get("prompt") or ""
                        let snap_text = if py_truthy(get(row, "snapshot")) {
                            get(row, "snapshot").unwrap().clone()
                        } else if py_truthy(get(row, "prompt")) {
                            get(row, "prompt").unwrap().clone()
                        } else {
                            Value::String(String::new())
                        };
                        (true_label, snap_text)
                    }
                };
            let snap_text = snap_text_val.as_str().unwrap_or("").to_string();
            let preds: Vec<String> = re
                .decision
                .captures_iter(&text)
                .map(|c| c[1].to_string())
                .collect();
            let pred = preds.last().map(|s| s.as_str());
            if pred.is_none() {
                t.pred_missing += 1;
            }
            if re.format.is_match(py_strip(&text)) {
                t.format_ok += 1;
            }
            let true_label_str = true_label.as_ref().and_then(|v| v.as_str());
            if matches!(true_label_str, Some("LONG") | Some("FLAT")) {
                let tl = true_label_str.unwrap();
                if pred == Some(tl) {
                    t.label_match += 1;
                }
                if tl == "LONG" {
                    t.true_long += 1;
                    t.long_correct += i64::from(pred == Some("LONG"));
                } else {
                    t.true_flat += 1;
                    t.flat_correct += i64::from(pred == Some("FLAT"));
                }
            }
            if py_truthy(Some(&snap_text_val))
                || get(row, "features").map(|f| f.is_object()).unwrap_or(false)
            {
                let (n_num, n_match, invented) =
                    numeric_check(&text, &allowed_values(&snap_text, row));
                t.numeric_checked += 1;
                t.numbers_total += n_num;
                t.numbers_matched += n_match;
                t.invented_total += invented.len() as i64;
                for tok in &invented {
                    t.invented_examples.inc(tok);
                }
                if invented.is_empty() {
                    t.numeric_clean += 1;
                }
            }
            let strong: Vec<String> = re
                .future_strong
                .captures_iter(&text)
                .map(|c| c[1].to_lowercase())
                .collect();
            if !strong.is_empty() {
                t.future_strong += 1;
                for s in &strong {
                    t.future_examples.inc(s);
                }
            }
            if re.future_weak.is_match(&text) {
                t.future_weak += 1;
            }
        }
    }

    let mut out_teachers = Map::new();
    for (name, t) in &teachers {
        let ns = t.n_success;
        let labelled = t.true_long + t.true_flat;
        let med: Option<f64> = if t.latencies_ms.is_empty() {
            None
        } else {
            let mut sorted = t.latencies_ms.clone();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let mid = sorted.len() / 2;
            let median = if sorted.len() % 2 == 1 {
                sorted[mid]
            } else {
                (sorted[mid - 1] + sorted[mid]) / 2.0
            };
            Some(py_round(median, 1))
        };
        let mut o = Map::new();
        o.insert(
            "probe_files".into(),
            Value::Array(
                t.probe_files
                    .iter()
                    .map(|f| Value::String(f.clone()))
                    .collect(),
            ),
        );
        o.insert("n".into(), Value::from(t.n));
        o.insert("n_success".into(), Value::from(ns));
        o.insert("success_rate".into(), rate(ns, t.n));
        o.insert("label_match_rate".into(), rate(t.label_match, labelled));
        o.insert(
            "label_match".into(),
            Value::String(format!("{}/{}", t.label_match, labelled)),
        );
        o.insert("long_recall".into(), rate(t.long_correct, t.true_long));
        o.insert(
            "long_recall_counts".into(),
            Value::String(format!("{}/{}", t.long_correct, t.true_long)),
        );
        o.insert("flat_recall".into(), rate(t.flat_correct, t.true_flat));
        o.insert(
            "flat_recall_counts".into(),
            Value::String(format!("{}/{}", t.flat_correct, t.true_flat)),
        );
        o.insert("pred_missing".into(), Value::from(t.pred_missing));
        o.insert("format_compliance_rate".into(), rate(t.format_ok, ns));
        o.insert(
            "format_ok".into(),
            Value::String(format!("{}/{}", t.format_ok, ns)),
        );
        o.insert(
            "numeric_fidelity_rate".into(),
            rate(t.numeric_clean, t.numeric_checked),
        );
        o.insert(
            "numeric_clean".into(),
            Value::String(format!("{}/{}", t.numeric_clean, t.numeric_checked)),
        );
        o.insert(
            "number_level_fidelity".into(),
            rate(t.numbers_matched, t.numbers_total),
        );
        o.insert(
            "numbers_matched".into(),
            Value::String(format!("{}/{}", t.numbers_matched, t.numbers_total)),
        );
        o.insert(
            "invented_numbers_total".into(),
            Value::from(t.invented_total),
        );
        o.insert(
            "invented_examples".into(),
            Value::Object(t.invented_examples.most_common(10)),
        );
        o.insert("future_language_flags".into(), Value::from(t.future_strong));
        o.insert("future_language_rate".into(), rate(t.future_strong, ns));
        o.insert("future_weak_framing".into(), Value::from(t.future_weak));
        o.insert(
            "future_examples".into(),
            Value::Object(t.future_examples.most_common(10)),
        );
        o.insert(
            "median_latency_ms".into(),
            med.map(float_value).unwrap_or(Value::Null),
        );
        o.insert(
            "median_latency_s".into(),
            match med {
                Some(m) if m != 0.0 => float_value(py_round(m / 1000.0, 3)),
                _ => Value::Null,
            },
        );
        o.insert("snapshots_joined".into(), Value::from(t.joined));
        o.insert("snapshots_unjoined".into(), Value::from(t.unjoined));
        o.insert(
            "label_disagreements_vs_snapshot".into(),
            Value::from(t.label_disagreements),
        );
        out_teachers.insert(name.clone(), Value::Object(o));
    }

    let snap_long = snaps
        .snaps
        .iter()
        .filter(|s| get(s, "label").and_then(|v| v.as_str()) == Some("LONG"))
        .count() as i64;
    let snap_flat = snaps
        .snaps
        .iter()
        .filter(|s| get(s, "label").and_then(|v| v.as_str()) == Some("FLAT"))
        .count() as i64;

    let mut snapshots_obj = Map::new();
    snapshots_obj.insert("path".into(), Value::String(snapshots_path.to_string()));
    snapshots_obj.insert("n".into(), Value::from(snaps.snaps.len() as i64));
    snapshots_obj.insert("long".into(), Value::from(snap_long));
    snapshots_obj.insert("flat".into(), Value::from(snap_flat));

    let mut definitions = Map::new();
    definitions.insert(
        "rates_denominator".into(),
        Value::String(
            "successful responses (label rates: successful with a deterministic label)".into(),
        ),
    );
    definitions.insert(
        "format".into(),
        Value::String("stripped response ends with 'Decision: LONG|FLAT'".into()),
    );
    definitions.insert(
        "numeric_fidelity".into(),
        Value::String(
            "response numbers must match a snapshot number within rounding tolerance \
             (0.5*10^-decimals); constants {0.63,0.53,0.10,0.2,0.5,0.05,55,72,100} \
             allowed; integers abs<=10 and time-unit labels exempt"
                .into(),
        ),
    );
    definitions.insert(
        "future_language".into(),
        Value::String(
            "strong leakage phrases only; weak temporal framing (next hour etc.) \
             counted separately"
                .into(),
        ),
    );

    let mut result = Map::new();
    result.insert("generated_at".into(), Value::String(generated_at()));
    result.insert(
        "status".into(),
        Value::String(
            if files.is_empty() {
                "waiting_no_probe_files"
            } else {
                "scored"
            }
            .into(),
        ),
    );
    result.insert("probe_dir".into(), Value::String(probe_dir.to_string()));
    result.insert(
        "probe_files".into(),
        Value::Array(files.into_iter().map(Value::String).collect()),
    );
    result.insert("malformed_lines".into(), Value::from(malformed));
    result.insert("snapshots".into(), Value::Object(snapshots_obj));
    result.insert("teachers".into(), Value::Object(out_teachers));
    result.insert("definitions".into(), Value::Object(definitions));
    Ok(Value::Object(result))
}

// ---------- markdown ----------

fn pct(v: Option<f64>) -> String {
    match v {
        None => "n/a".into(),
        Some(v) => format!("{:.1}%", v * 100.0),
    }
}

fn dict_repr(v: Option<&Value>) -> String {
    match v.and_then(|x| x.as_object()) {
        Some(o) if !o.is_empty() => {
            let items: Vec<String> = o
                .iter()
                .map(|(k, val)| format!("{}: {}", py_repr_str(k), py_repr(val)))
                .collect();
            format!("{{{}}}", items.join(", "))
        }
        _ => "{}".into(),
    }
}

fn render_md(result: &Value) -> String {
    let s = |v: Option<&Value>| v.and_then(|x| x.as_str()).unwrap_or("").to_string();
    let i = |v: Option<&Value>| v.and_then(|x| x.as_i64()).unwrap_or(0);
    let f = |v: Option<&Value>| v.and_then(|x| x.as_f64());
    let probe_files: Vec<String> = get(result, "probe_files")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    let snaps = get(result, "snapshots").cloned().unwrap_or(Value::Null);
    let mut lines: Vec<String> = vec![
        "# Teacher bakeoff scores (deterministic, code-scored)".into(),
        String::new(),
        format!(
            "Generated: {} · status: `{}` · probe files: {} · snapshots: {} ({} LONG / {} FLAT)",
            s(get(result, "generated_at")),
            s(get(result, "status")),
            if probe_files.is_empty() {
                "none yet".to_string()
            } else {
                probe_files.join(", ")
            },
            i(get(&snaps, "n")),
            i(get(&snaps, "long")),
            i(get(&snaps, "flat")),
        ),
        String::new(),
    ];
    let teachers = get(result, "teachers")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    if teachers.is_empty() {
        lines.push(
            "No `*_probe.jsonl` files yet — scorer ready and waiting. \
             Re-run `python3 score_teachers.py` when probes land."
                .into(),
        );
        lines.push(String::new());
    } else {
        lines.push(
            "| Teacher | n | Success | Label match | LONG recall | FLAT recall | Format | \
             Numeric fidelity | Future flags | Median latency |"
                .into(),
        );
        lines.push("|---|---|---|---|---|---|---|---|---|---|".into());
        for (name, t) in &teachers {
            let lat = match f(get(t, "median_latency_ms")) {
                None => "n/a".to_string(),
                Some(m) => format!("{m:.0} ms"),
            };
            lines.push(format!(
                "| {name} | {} | {} ({}/{}) | {} ({}) | {} ({}) | {} ({}) | {} ({}) | \
                 {} ({} clean, {} invented) | {} strong / {} weak | {lat} |",
                i(get(t, "n")),
                pct(f(get(t, "success_rate"))),
                i(get(t, "n_success")),
                i(get(t, "n")),
                pct(f(get(t, "label_match_rate"))),
                s(get(t, "label_match")),
                pct(f(get(t, "long_recall"))),
                s(get(t, "long_recall_counts")),
                pct(f(get(t, "flat_recall"))),
                s(get(t, "flat_recall_counts")),
                pct(f(get(t, "format_compliance_rate"))),
                s(get(t, "format_ok")),
                pct(f(get(t, "numeric_fidelity_rate"))),
                s(get(t, "numeric_clean")),
                i(get(t, "invented_numbers_total")),
                i(get(t, "future_language_flags")),
                i(get(t, "future_weak_framing")),
            ));
        }
        lines.push(String::new());
        for (name, t) in &teachers {
            let inv = get(t, "invented_examples");
            let fut = get(t, "future_examples");
            let nonempty = |v: Option<&Value>| {
                v.and_then(|x| x.as_object()).map(|o| !o.is_empty()).unwrap_or(false)
            };
            if nonempty(inv) || nonempty(fut) {
                lines.push(format!(
                    "- {name}: invented examples {}; future phrases {}; unjoined {}, \
                     label disagreements {}.",
                    dict_repr(inv),
                    dict_repr(fut),
                    i(get(t, "snapshots_unjoined")),
                    i(get(t, "label_disagreements_vs_snapshot")),
                ));
            }
        }
        lines.push(String::new());
    }
    lines.push(
        "Definitions: rates over successful responses; format = response ends \
         `Decision: LONG|FLAT`; numeric fidelity = every response number matches a \
         snapshot number within rounding tolerance (constants 0.63/0.53/0.10 etc. \
         allowed; integers ≤10 and time-unit labels exempt); future flags = strong \
         leakage phrases, weak horizon framing counted separately. Full counts in \
         `teacher_scores.json`."
            .into(),
    );
    lines.push(String::new());
    lines.join("\n")
}

// ---------- self-test ----------

fn self_test() -> Result<i32, String> {
    use serde_json::json;
    let dir = std::env::temp_dir().join(format!(
        "score_teachers_selftest_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).map_err(|e| format!("self-test tempdir: {e}"))?;
    let result = (|| -> Result<i32, String> {
        let snaps = vec![
            json!({"snapshot": "Snapshot 2026-08-11 13:36 UTC: spot close 75.7500 USDT. Past spot returns 15m -0.145%, 60m +0.930%, 240m +1.315%, 1440m +0.766%. RSI14 61.9; EMA12-26 spread +0.183%.",
                   "label": "LONG", "ts": "2026-08-11T13:36:00Z"}),
            json!({"snapshot": "Snapshot 2026-09-28 17:38 UTC: spot close 119.8100 USDT. Past spot returns 15m -0.042%, 60m +0.234%, 240m -0.208%, 1440m -1.755%. RSI14 52.7; EMA12-26 spread +0.029%.",
                   "label": "FLAT", "ts": "2026-09-28T17:38:00Z"}),
        ];
        let sp = dir.join("snapshots.jsonl");
        let write_jsonl = |path: &Path, rows: &[Value]| -> Result<(), String> {
            let mut body = String::new();
            for r in rows {
                body.push_str(&serde_json::to_string(r).unwrap());
                body.push('\n');
            }
            std::fs::write(path, body).map_err(|e| format!("self-test write: {e}"))
        };
        write_jsonl(&sp, &snaps)?;
        let rows_a = vec![
            json!({"id": "2026-08-11T13:36:00Z", "label": "LONG", "status": 200,
                   "latency_ms": 1000,
                   "text": "60m return +0.93% at 75.8, RSI 61.9, hurdle 0.53% over 24h.\nDecision: LONG"}),
            json!({"id": "2026-09-28T17:38:00Z", "label": "FLAT", "status": 200,
                   "latency_ms": 3000,
                   "text": "Price 999.99 will rise, RSI 52.7.\nDecision: FLAT"}),
            json!({"id": "2026-08-11T13:36:00Z", "label": "LONG", "status": 200,
                   "latency_ms": 2000,
                   "text": "Next hour unclear, spread +0.183%.\nDecision: FLAT"}),
            json!({"id": "2026-09-28T17:38:00Z", "label": "FLAT", "status": 503,
                   "latency_ms": 500, "text": "", "error": "unavailable"}),
        ];
        let rows_b = vec![
            json!({"id": "2026-09-28T17:38:00Z", "label": "FLAT", "status": 200,
                   "latency_s": 1.5, "text": "RSI 52.7 looks neutral, staying out."}),
        ];
        write_jsonl(&dir.join("alpha_probe.jsonl"), &rows_a)?;
        write_jsonl(&dir.join("beta_probe.jsonl"), &rows_b)?;

        let res = score(
            &dir.to_string_lossy(),
            &sp.to_string_lossy(),
        )?;
        let teachers = get(&res, "teachers").cloned().unwrap_or(Value::Null);
        let a = get(&teachers, "alpha").cloned().unwrap_or(Value::Null);
        let b = get(&teachers, "beta").cloned().unwrap_or(Value::Null);
        let check = |cond: bool, what: &str, who: &Value| -> Result<(), String> {
            if cond {
                Ok(())
            } else {
                Err(format!(
                    "self-test assertion failed: {what}: {}",
                    py_dumps_indent1(who)
                ))
            }
        };
        let gi = |v: &Value, k: &str| get(v, k).and_then(|x| x.as_i64());
        let gf = |v: &Value, k: &str| get(v, k).and_then(|x| x.as_f64());
        let gs = |v: &Value, k: &str| get(v, k).and_then(|x| x.as_str()).map(String::from);
        check(gi(&a, "n") == Some(4) && gf(&a, "success_rate") == Some(0.75), "a n/success_rate", &a)?;
        check(gs(&a, "label_match").as_deref() == Some("2/3"), "a label_match", &a)?;
        check(gs(&a, "long_recall_counts").as_deref() == Some("1/2"), "a long_recall_counts", &a)?;
        check(gs(&a, "flat_recall_counts").as_deref() == Some("1/1"), "a flat_recall_counts", &a)?;
        check(gs(&a, "format_ok").as_deref() == Some("3/3"), "a format_ok", &a)?;
        check(gs(&a, "numeric_clean").as_deref() == Some("2/3"), "a numeric_clean", &a)?;
        check(gi(&a, "invented_numbers_total") == Some(1), "a invented_numbers_total", &a)?;
        check(gi(&a, "future_language_flags") == Some(1), "a future_language_flags", &a)?;
        check(gi(&a, "future_weak_framing") == Some(1), "a future_weak_framing", &a)?;
        check(gf(&a, "median_latency_ms") == Some(2000.0), "a median_latency_ms", &a)?;
        check(
            gs(&b, "format_ok").as_deref() == Some("0/1") && gi(&b, "pred_missing") == Some(1),
            "b format_ok/pred_missing",
            &b,
        )?;
        check(
            gs(&b, "label_match").as_deref() == Some("0/1")
                && gf(&b, "median_latency_ms") == Some(1500.0),
            "b label_match/median_latency_ms",
            &b,
        )?;
        check(render_md(&res).contains("alpha"), "render_md contains alpha", &res)?;
        let mut pair = Map::new();
        pair.insert("alpha".into(), a);
        pair.insert("beta".into(), b);
        let dump = py_dumps_indent1(&Value::Object(pair));
        let truncated: String = dump.chars().take(1200).collect();
        println!("self-test PASS: {truncated}");
        Ok(0)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

// ---------- CLI ----------

fn live_bakeoff_dir() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    format!("{home}/workspace/solana_trading_factory_8b/v15_work/teacher_bakeoff")
}

/// Canonicalize as far as possible (existing prefix), else absolutize
/// and normalize `.`/`..` lexically. For the live-scores shadow guard.
fn canon_path(p: &Path) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(p) {
        return c;
    }
    if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
        if let Ok(c) = std::fs::canonicalize(parent) {
            return c.join(name);
        }
    }
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(p)
    };
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

const USAGE: &str = "usage: score-teachers [--dir DIR] [--snapshots PATH] \
                     [--out-json PATH] [--out-md PATH] [--self-test]";

pub fn run(args: &[String]) -> Result<i32, String> {
    let live_dir = live_bakeoff_dir();
    let mut dir = live_dir.clone();
    let mut snapshots = format!(
        "{}/teacher_xingchi/snapshots.jsonl",
        Path::new(&live_dir)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    );
    let mut out_json: Option<String> = None;
    let mut out_md: Option<String> = None;
    let mut self_test_flag = false;

    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let (flag, inline_val) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        let take_value = |i: &mut usize| -> Option<String> {
            if let Some(v) = &inline_val {
                return Some(v.clone());
            }
            *i += 1;
            args.get(*i).cloned()
        };
        match flag {
            "--dir" => match take_value(&mut i) {
                Some(v) => dir = v,
                None => {
                    eprintln!("{USAGE}\nerror: --dir requires a value");
                    return Ok(2);
                }
            },
            "--snapshots" => match take_value(&mut i) {
                Some(v) => snapshots = v,
                None => {
                    eprintln!("{USAGE}\nerror: --snapshots requires a value");
                    return Ok(2);
                }
            },
            "--out-json" => match take_value(&mut i) {
                Some(v) => out_json = Some(v),
                None => {
                    eprintln!("{USAGE}\nerror: --out-json requires a value");
                    return Ok(2);
                }
            },
            "--out-md" => match take_value(&mut i) {
                Some(v) => out_md = Some(v),
                None => {
                    eprintln!("{USAGE}\nerror: --out-md requires a value");
                    return Ok(2);
                }
            },
            "--self-test" => self_test_flag = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(0);
            }
            other => {
                eprintln!("{USAGE}\nerror: unrecognized argument: {other}");
                return Ok(2);
            }
        }
        i += 1;
    }

    if self_test_flag {
        return self_test();
    }

    let json_path = out_json
        .unwrap_or_else(|| Path::new(&dir).join("teacher_scores.json").to_string_lossy().into_owned());
    let md_path = out_md
        .unwrap_or_else(|| Path::new(&dir).join("teacher_scores.md").to_string_lossy().into_owned());
    // Shadow guard: never overwrite the live scores. Covers the omitted
    // --out-* case when --dir is the live bakeoff dir, and explicit
    // --out-* paths pointing at the live files.
    for target in [&json_path, &md_path] {
        let canon = canon_path(Path::new(target));
        for live_name in ["teacher_scores.json", "teacher_scores.md"] {
            if canon == canon_path(&Path::new(&live_dir).join(live_name)) {
                return Err(format!(
                    "refusing to overwrite live teacher scores ({target}): shadow only, \
                     never overwrite live scores; pass --out-json/--out-md shadow paths \
                     (or a non-live --dir)"
                ));
            }
        }
    }

    let result = score(&dir, &snapshots)?;
    std::fs::write(&json_path, format!("{}\n", py_dumps_indent1(&result)))
        .map_err(|e| format!("cannot write {json_path}: {e}"))?;
    let md = render_md(&result);
    std::fs::write(&md_path, &md).map_err(|e| format!("cannot write {md_path}: {e}"))?;
    println!("{md}");
    Ok(0)
}
