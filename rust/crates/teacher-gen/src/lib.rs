//! Teacher-generation consolidation (Phase 5): one binary replacing the
//! per-lane Python copies (generate_teacher_slice{,_inception,_inception_odd},
//! run_teacher_{cohere,agnes_odd} lanes, ~3,293 LOC). Deterministic label
//! validation is identical to validator 1.0.0; teacher explains GIVEN label.
//! Dry-run by default, shadow-only out-dir, keys file-to-file via env var
//! NAMES, never printed/argv (curl config chmod 600). Max 2 lanes parallel
//! (2 keys), each own slice/rejects/checkpoint/audit/lock, courtesy per lane,
//! HTTP 429 aborts that lane. Resume: append+fsync, torn final line dropped.

use data_tools::pycompat::{py_dumps, sha256_hex};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const VALIDATOR_VERSION: &str = "1.0.0";
pub const INSTRUCTION: &str = "Instruction: Paper-only SOL spot decision, long/flat only, no leverage or shorting. Using only the past snapshot, choose LONG or FLAT.";
const MIN_CHARS: usize = 300;
const MAX_CHARS: usize = 3500;

fn num_re() -> &'static Regex { static R: OnceLock<Regex> = OnceLock::new(); R.get_or_init(|| Regex::new(r"[+-]?\d+(?:\.\d+)?\s*%?").unwrap()) }
fn dec_re() -> &'static Regex { static R: OnceLock<Regex> = OnceLock::new(); R.get_or_init(|| Regex::new(r"(?m)^Decision:\s*(LONG|FLAT)\s*$").unwrap()) }
fn future_re() -> &'static Regex { static R: OnceLock<Regex> = OnceLock::new(); R.get_or_init(|| Regex::new(r"(?i)\b(will\s+(rise|fall|go|move|reach|hit|drop|increase|decrease|rally|decline|recover)|guaranteed|certain\s+to|definitely\s+(will|rise|fall)|forward\s+return|fwd\s*60|subsequently|afterwards?\s+(price|it|the)|in\s+the\s+future|next\s+hour'?s\s+(return|move|price)|outcome\s+was|turned\s+out)\b").unwrap()) }
fn forbidden_re() -> &'static Regex { static R: OnceLock<Regex> = OnceLock::new(); R.get_or_init(|| Regex::new(r"(?i)\b(go\s+short|shorting|sell\s+(now|the|sol)|use\s+leverage|leveraged\s+(long|position|entry))\b").unwrap()) }

pub fn sha256_text(t: &str) -> String { sha256_hex(t.as_bytes()) }
pub fn sha256_file(p: &Path) -> String { sha256_hex(&fs::read(p).unwrap_or_default()) }

pub fn utcnow() -> String {
    let s = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let (days, rem) = (s.div_euclid(86400), s.rem_euclid(86400));
    // civil-from-days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe/1460 + doe/36524 - doe/146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365*yoe + yoe/4 - yoe/100);
    let mp = (5*doy + 2)/153;
    let d = doy - (153*mp+2)/5 + 1;
    let m = if mp < 10 { mp+3 } else { mp-9 };
    let y = if m <= 2 { y+1 } else { y };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}+00:00", y, m, d, rem/3600, rem%3600/60, rem%60)
}

pub fn prompt_for(snapshot: &str, label: &str) -> String {
    format!("Paper-only SOL spot decision, long/flat only, no leverage or shorting. Round-trip cost hurdle is 0.63% (0.53% cost + 0.10% slippage buffer). The correct decision for this historical snapshot is {label}. Explain the cost-aware reasoning for that decision in 120-220 words of plain paragraphs (no markdown, no lists, no code fences). Use ONLY numbers that appear in the snapshot or the hurdle figures above; do not invent numbers, price levels, ranges or probabilities. Do not claim to know what happened next: no guaranteed/certain/will-rise/will-fall language. End with a blank line, then exactly one final line containing only the decision, on its own separate line with nothing before or after it on that line: Decision: {label}\n\n{snapshot}\n\nRemember: blank line, then a separate final line reading exactly: Decision: {label}")
}

pub fn snapshot_numbers(snapshot: &str) -> Vec<f64> {
    num_re().find_iter(snapshot).filter_map(|m| m.as_str().trim().trim_end_matches('%').trim().parse().ok()).collect()
}
fn matches(v: f64, allowed: &[f64]) -> bool {
    allowed.iter().any(|a| (v-a).abs() <= 0.0051 || (v.abs()-a.abs()).abs() <= 0.0051)
}
pub fn invented_numbers(trace: &str, snapshot: &str) -> Vec<String> {
    let mut allowed = snapshot_numbers(snapshot);
    allowed.extend([0.63, 0.53, 0.10]);
    let mut bad = Vec::new();
    for m in num_re().find_iter(trace) {
        let tok = m.as_str();
        let is_pct = tok.trim().ends_with('%');
        let value: f64 = match tok.trim().trim_end_matches('%').trim().parse() { Ok(v) => v, Err(_) => continue };
        if matches(value, &allowed) { continue; }
        if !is_pct && [0.0,1.0,2.0,3.0,24.0].contains(&value) { continue; }
        bad.push(tok.trim().to_string());
    }
    bad
}

/// Identical to Python validate(): None = accepted.
pub fn validate(trace: &str, snapshot: &str, label: &str, served: Option<&str>, requested: Option<&str>, allow_prefix: bool) -> Option<String> {
    if let (Some(s), Some(r)) = (served, requested) {
        if s != r && !(allow_prefix && s.starts_with(r)) {
            return Some(format!("served_model_mismatch:{s}"));
        }
    }
    if trace.trim().is_empty() { return Some("empty_response".into()); }
    let text = trace.trim();
    if text.contains("```") || text.starts_with('{') || text.starts_with('#') {
        return Some("format_fail:markdown_or_json".into());
    }
    let n = text.chars().count();
    if !(MIN_CHARS..=MAX_CHARS).contains(&n) { return Some(format!("format_fail:length_{n}")); }
    let decisions: Vec<String> = dec_re().captures_iter(text).map(|c| c[1].to_string()).collect();
    if decisions.len() != 1 { return Some(format!("missing_or_extra_decision:{}", decisions.len())); }
    let last = text.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("").trim();
    if last != format!("Decision: {label}") {
        if decisions[0] != label { return Some(format!("label_mismatch:{}!={label}", decisions[0])); }
        return Some("decision_not_final_line".into());
    }
    if let Some(m) = future_re().find(text) {
        return Some(format!("future_language:{}", m.as_str().to_lowercase()));
    }
    if forbidden_re().is_match(text) { return Some("format_fail:forbidden_action".into()); }
    let bad = invented_numbers(text, snapshot);
    if !bad.is_empty() {
        let mut u: Vec<String> = bad.into_iter().collect::<HashSet<_>>().into_iter().collect();
        u.sort(); u.truncate(5);
        return Some(format!("invented_numbers:{}", u.join(",")));
    }
    None
}

// ------------------------------------------------------------- storage
pub fn load_jsonl_resume(path: &Path) -> Result<(Vec<Value>, usize), String> {
    if !path.exists() { return Ok((vec![], 0)); }
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let lines: Vec<&str> = text.lines().collect();
    let mut rows = Vec::new(); let mut torn = 0;
    for (i, line) in lines.iter().enumerate() {
        if line.trim().is_empty() { continue; }
        match serde_json::from_str::<Value>(line) {
            Ok(v) => rows.push(v),
            Err(_) if i == lines.len()-1 => torn += 1,
            Err(_) => return Err(format!("corrupt non-final line {} in {}", i+1, path.display())),
        }
    }
    if torn > 0 {
        let tmp = path.with_extension("jsonl.tmp");
        let mut f = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        for r in &rows { writeln!(f, "{}", py_dumps(r)).map_err(|e| e.to_string())?; }
        f.sync_all().ok(); fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    }
    Ok((rows, torn))
}
pub fn append_jsonl(path: &Path, row: &Value) {
    let mut f = OpenOptions::new().create(true).append(true).open(path).expect("append jsonl");
    writeln!(f, "{}", py_dumps(row)).expect("write jsonl");
    f.sync_all().ok();
}
fn sort_value(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let sorted: BTreeMap<&String, &Value> = m.iter().collect();
            Value::Object(sorted.into_iter().map(|(k, v)| (k.clone(), sort_value(v))).collect())
        }
        Value::Array(a) => Value::Array(a.iter().map(sort_value).collect()),
        _ => v.clone(),
    }
}
pub fn write_json_atomic(path: &Path, obj: &Value) {
    // Python json.dump(indent=2, sort_keys=True) + newline, ensure_ascii.
    let sorted = sort_value(obj);
    let text = py_dumps_indent2(&sorted);
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    { let mut f = fs::File::create(&tmp).expect("tmp"); write!(f, "{text}\n").expect("write"); f.sync_all().ok(); }
    fs::rename(&tmp, path).expect("rename");
}
fn py_dumps_indent2(v: &Value) -> String {
    // Reuse py_dumps for scalars/strings; structural pretty like Python.
    fn rec(v: &Value, ind: usize) -> String {
        match v {
            Value::Object(m) => {
                if m.is_empty() { return "{}".into(); }
                let pad = " ".repeat(ind+2); let close = " ".repeat(ind);
                let items: Vec<String> = m.iter().map(|(k, val)| format!("{pad}{}: {}", py_dumps(&Value::String(k.clone())), rec(val, ind+2))).collect();
                format!("{{\n{}\n{close}}}", items.join(",\n"))
            }
            Value::Array(a) => {
                if a.is_empty() { return "[]".into(); }
                let pad = " ".repeat(ind+2); let close = " ".repeat(ind);
                let items: Vec<String> = a.iter().map(|val| format!("{pad}{}", rec(val, ind+2))).collect();
                format!("[\n{}\n{close}]", items.join(",\n"))
            }
            _ => py_dumps(v),
        }
    }
    rec(v, 0)
}

pub struct RunLock { path: PathBuf, acquired: bool }
impl RunLock {
    pub fn acquire(path: PathBuf) -> Result<Self, String> {
        if let Ok(t) = fs::read_to_string(&path) {
            if let Ok(pid) = t.trim().parse::<u32>() {
                if Path::new(&format!("/proc/{pid}")).exists() {
                    return Err(format!("another live run holds {} (pid {pid})", path.display()));
                }
            }
        }
        fs::write(&path, std::process::id().to_string()).map_err(|e| e.to_string())?;
        Ok(Self { path, acquired: true })
    }
}
impl Drop for RunLock { fn drop(&mut self) { if self.acquired { let _ = fs::remove_file(&self.path); } } }

// ------------------------------------------------------------- lanes
#[derive(Clone, Debug, PartialEq)]
pub enum Selector { Even, Odd, All, Range(usize, usize), List(Vec<usize>) }
impl Selector {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "even" => Ok(Self::Even), "odd" => Ok(Self::Odd), "all" => Ok(Self::All),
            _ if s.starts_with("range:") => {
                let (a, b) = s[6..].split_once('-').ok_or("range:a-b")?;
                Ok(Self::Range(a.parse().map_err(|_| "range")?, b.parse().map_err(|_| "range")?))
            }
            _ if s.starts_with("list:") => {
                let text = fs::read_to_string(&s[5..]).map_err(|e| e.to_string())?;
                let mut v = Vec::new();
                for tok in text.split(|c: char| c == ',' || c.is_whitespace()) {
                    if !tok.is_empty() { v.push(tok.parse().map_err(|_| "list index")?); }
                }
                Ok(Self::List(v))
            }
            _ => Err(format!("unknown selector {s} (even|odd|all|range:a-b|list:path)")),
        }
    }
    pub fn contains(&self, i: usize) -> bool {
        match self { Self::Even => i%2==0, Self::Odd => i%2==1, Self::All => true,
            Self::Range(a,b) => i>=*a && i<*b, Self::List(v) => v.contains(&i) }
    }
    pub fn name(&self) -> String {
        match self { Self::Even=>"even".into(), Self::Odd=>"odd".into(), Self::All=>"all".into(),
            Self::Range(a,b)=>format!("range:{a}-{b}"), Self::List(v)=>format!("list:{}", v.len()) }
    }
}

#[derive(Clone, Debug)]
pub struct Lane { pub name: String, pub selector: Selector, pub env_prefix: String }
impl Lane {
    pub fn parse(s: &str) -> Result<Self, String> {
        let parts: Vec<&str> = s.splitn(3, ':').collect();
        // selector may itself contain ':' (range:/list:) -> name:selector:prefix
        // forms: name:even:PREFIX | name:range:0-10:PREFIX | name:list:path:PREFIX
        if parts.len() < 3 { return Err(format!("lane {s}: want name:selector:ENV_PREFIX")); }
        let (name, rest) = (parts[0], &s[parts[0].len()+1..]);
        let (sel, prefix) = if let Some(r) = rest.strip_prefix("range:") {
            let (rng, p) = r.rsplit_once(':').ok_or("lane range")?;
            (Selector::parse(&format!("range:{rng}"))?, p)
        } else if let Some(r) = rest.strip_prefix("list:") {
            let (path, p) = r.rsplit_once(':').ok_or("lane list")?;
            (Selector::parse(&format!("list:{path}"))?, p)
        } else {
            let (sel, p) = rest.split_once(':').ok_or("lane")?;
            (Selector::parse(sel)?, p)
        };
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c=='_' || c=='-') {
            return Err(format!("bad lane name {name}"));
        }
        Ok(Self { name: name.into(), selector: sel, env_prefix: prefix.into() })
    }
}

#[derive(Clone)]
pub struct ProviderCfg { pub base_url: String, pub api_key: String, pub model: String,
    pub style: String, pub timeout_s: f64, pub max_tokens: i64, pub temperature: f64,
    pub env_present: Map<String, Value> }
pub fn provider_config(prefix: &str) -> ProviderCfg {
    let get = |suffix: &str| std::env::var(format!("{prefix}_{suffix}")).unwrap_or_default();
    let mut present = Map::new();
    for suffix in ["BASE_URL", "API_KEY", "MODEL", "API_STYLE"] {
        present.insert(format!("{prefix}_{suffix}"), json!(!get(suffix).is_empty()));
    }
    ProviderCfg {
        base_url: get("BASE_URL").trim_end_matches('/').into(), api_key: get("API_KEY"),
        model: get("MODEL"),
        style: { let s = get("API_STYLE"); if s.is_empty() { "chat_completions".into() } else { s } },
        timeout_s: get("TIMEOUT_S").parse().unwrap_or(180.0),
        max_tokens: get("MAX_TOKENS").parse().unwrap_or(600),
        temperature: get("TEMPERATURE").parse().unwrap_or(0.3),
        env_present: present,
    }
}

pub struct ProviderError { pub reason: String, pub status: Option<u16> }

pub fn call_teacher(cfg: &ProviderCfg, prompt: &str, max_retries: u32, courtesy_s: f64) -> Result<(Option<String>, String), ProviderError> {
    let url = if cfg.base_url.ends_with("/chat/completions") { cfg.base_url.clone() }
        else { format!("{}/chat/completions", cfg.base_url) };
    let body = py_dumps(&json!({"model": cfg.model, "temperature": cfg.temperature,
        "max_tokens": cfg.max_tokens, "messages": [{"role":"user","content":prompt}]}));
    let mut last: Option<ProviderError> = None;
    for attempt in 0..=max_retries {
        if attempt > 0 {
            let wait = courtesy_s.max((5.0 * 2f64.powi(attempt as i32)).min(60.0));
            std::thread::sleep(Duration::from_secs_f64(wait));
        }
        match curl_once(cfg, &url, &body) {
            Ok(v) => return Ok(v),
            Err(e) => {
                if e.status == Some(429) { return Err(e); }
                if let Some(s) = e.status { if s < 500 { return Err(e); } }
                last = Some(e);
            }
        }
    }
    Err(last.unwrap())
}

fn curl_once(cfg: &ProviderCfg, url: &str, body: &str) -> Result<(Option<String>, String), ProviderError> {
    let uniq = format!("teacher-gen-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos());
    let dir = std::env::temp_dir();
    let cfg_path = dir.join(format!("{uniq}.curlcfg"));
    let data_path = dir.join(format!("{uniq}.json"));
    let cleanup = |a: &Path, b: &Path| { let _ = fs::remove_file(a); let _ = fs::remove_file(b); };
    fs::write(&data_path, body).map_err(|e| ProviderError{reason:format!("provider_error:{e}"),status:None})?;
    let cfg_text = format!("url = \"{}\"\nrequest = \"POST\"\nheader = \"Content-Type: application/json\"\nheader = \"User-Agent: Mozilla/5.0 Hermes-Agent/1.0\"\nheader = \"Authorization: Bearer {}\"\ndata-binary = \"@{}\"\nmax-time = {}\nsilent = true\nshow-error = true\nwrite-out = \"\\n%{{http_code}}\"\n",
        url.replace('"', ""), cfg.api_key.replace('"', ""), data_path.display(), cfg.timeout_s);
    fs::write(&cfg_path, cfg_text).map_err(|e| ProviderError{reason:format!("provider_error:{e}"),status:None})?;
    let _ = fs::set_permissions(&cfg_path, fs::Permissions::from_mode(0o600));
    let out = Command::new("curl").args(["-K", &cfg_path.to_string_lossy()]).output();
    cleanup(&cfg_path, &data_path);
    let out = out.map_err(|e| ProviderError{reason:format!("provider_error:curl_{}", e.kind()),status:None})?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let (payload, code) = match text.rsplit_once('\n') {
        Some((p, c)) => (p.to_string(), c.trim().parse::<u16>().unwrap_or(0)),
        None => (text.clone(), 0),
    };
    if code == 429 { return Err(ProviderError{reason:"rate_limited_429_abort".into(),status:Some(429)}); }
    if code >= 400 || code == 0 {
        return Err(ProviderError{reason:format!("http_{code}"),status:Some(code)});
    }
    let resp: Value = serde_json::from_str(&payload)
        .map_err(|_| ProviderError{reason:"provider_error:JSONDecodeError".into(),status:None})?;
    let choice = &resp["choices"][0];
    if choice.is_null() { return Err(ProviderError{reason:"provider_error:KeyError".into(),status:None}); }
    let finish = choice.get("finish_reason").and_then(|v| v.as_str());
    if let Some(f) = finish { if f != "stop" {
        return Err(ProviderError{reason:format!("truncated:{f}"),status:None});
    }}
    let content = choice["message"]["content"].as_str()
        .ok_or_else(|| ProviderError{reason:"provider_error:KeyError".into(),status:None})?.to_string();
    Ok((resp.get("model").and_then(|m| m.as_str()).map(|s| s.to_string()), content))
}

// ------------------------------------------------------------- snapshots
#[derive(Clone)]
pub struct Snap { pub orig_index: usize, pub ts: String, pub label: String, pub snapshot: String, pub hash: String }
pub fn load_snapshots(path: &Path, sel: &Selector) -> Result<(Vec<Snap>, usize), String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut rows = Vec::new(); let mut seen_ts = HashSet::new(); let mut seen_snap = HashSet::new(); let mut dupes = 0;
    for (i, line) in text.lines().enumerate() {
        if !sel.contains(i) || line.trim().is_empty() { continue; }
        let r: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        let (ts, label, snapshot): (String, String, String) = (r["ts"].as_str().unwrap_or("").into(), r["label"].as_str().unwrap_or("").into(), r["snapshot"].as_str().unwrap_or("").into());
        let hash = sha256_text(&format!("{snapshot}|{label}"));
        if seen_ts.contains(&ts) || seen_snap.contains(&hash) { dupes += 1; continue; }
        seen_ts.insert(ts.clone()); seen_snap.insert(hash.clone());
        rows.push(Snap { orig_index: i, ts, label, snapshot, hash });
    }
    rows.sort_by(|a, b| {
        let ka = if a.label == "LONG" { 0 } else { 1 }; let kb = if b.label == "LONG" { 0 } else { 1 };
        ka.cmp(&kb).then(a.ts.cmp(&b.ts))
    });
    Ok((rows, dupes))
}

pub fn time_estimates(target: i64, courtesy_s: f64) -> Value {
    let mut out = Map::new();
    for acc in [0.97f64, 0.90, 0.80] {
        let calls = target as f64 / acc;
        let r2 = |x: f64| (x * 100.0).round() / 100.0;
        out.insert(format!("acceptance_{acc}"), json!({
            "calls_approx": calls.round() as i64,
            "hours_at_latency_2.5s": r2(calls * (2.5 + courtesy_s) / 3600.0),
            "hours_at_latency_15s": r2(calls * (15.0 + courtesy_s) / 3600.0),
            "hours_at_latency_30s": r2(calls * (30.0 + courtesy_s) / 3600.0),
        }));
    }
    Value::Object(out)
}

#[derive(Clone)]
pub struct Opts {
    pub snapshots: PathBuf, pub out_dir: PathBuf, pub target: i64, pub live: bool,
    pub pilot: bool, pub pilot_into_slice: bool, pub max_calls: Option<i64>,
    pub max_attempts: i64, pub courtesy_s: f64, pub max_retries: u32, pub allow_prefix: bool,
}

pub fn run_lane(lane: &Lane, opts: &Opts) -> Result<i32, String> {
    let (rows, input_dupes) = load_snapshots(&opts.snapshots, &lane.selector)?;
    let mut label_counts: BTreeMap<String, i64> = BTreeMap::new();
    for r in &rows { *label_counts.entry(r.label.clone()).or_default() += 1; }
    let cfg = provider_config(&lane.env_prefix);
    let mut max_calls = opts.max_calls;
    if opts.pilot { max_calls = Some(max_calls.map_or(5, |m| m.min(5))); }
    if opts.live {
        let missing: Vec<String> = ["BASE_URL","API_KEY","MODEL"].iter()
            .filter(|s| std::env::var(format!("{}_{s}", lane.env_prefix)).map(|v| v.is_empty()).unwrap_or(true))
            .map(|s| format!("{}_{s}", lane.env_prefix)).collect();
        if !missing.is_empty() { return Err(format!("live mode requires env vars (names only): {}", missing.join(", "))); }
        if cfg.style != "chat_completions" { return Err(format!("unsupported {}_API_STYLE={:?}; only chat_completions", lane.env_prefix, cfg.style)); }
    }
    let slice_name = if opts.pilot && !opts.pilot_into_slice {
        format!("teacher_pilot_{}.jsonl", lane.name)
    } else { format!("teacher_slice_{}.jsonl", lane.name) };
    let slice_path = opts.out_dir.join(&slice_name);
    let rejects_path = opts.out_dir.join(format!("teacher_rejects_{}.jsonl", lane.name));
    let checkpoint_path = opts.out_dir.join(format!("checkpoint_{}.json", lane.name));
    let audit_path = opts.out_dir.join(format!("generation_audit_{}.json", lane.name));
    let (mut accepted_rows, torn_a) = load_jsonl_resume(&slice_path)?;
    let (mut reject_rows, torn_r) = load_jsonl_resume(&rejects_path)?;
    let mut accepted_hashes: HashSet<String> = accepted_rows.iter().filter_map(|r| r["snapshot_sha256"].as_str().map(|s| s.into())).collect();
    let mut completion_hashes: HashSet<String> = accepted_rows.iter().filter_map(|r| r["completion_sha256"].as_str().map(|s| s.into())).collect();
    let mut attempts: HashMap<String, i64> = HashMap::new();
    for r in &reject_rows {
        let reason = r["reject_reason"].as_str().unwrap_or("");
        if !reason.starts_with("provider_error") && !reason.starts_with("http_") && !reason.starts_with("rate_limited") {
            if let Some(h) = r["snapshot_sha256"].as_str() { *attempts.entry(h.into()).or_default() += 1; }
        }
    }
    for h in &accepted_hashes { *attempts.entry(h.clone()).or_default() += 1; }
    let mut queue: Vec<Snap> = rows.iter().filter(|r| !accepted_hashes.contains(&r.hash)
        && *attempts.get(&r.hash).unwrap_or(&0) < opts.max_attempts).cloned().collect();
    let exhausted = rows.iter().filter(|r| !accepted_hashes.contains(&r.hash)
        && *attempts.get(&r.hash).unwrap_or(&0) >= opts.max_attempts).count();
    let mut run = json!({"started_at": utcnow(),
        "mode": if opts.live { if opts.pilot {"pilot"} else {"live"} } else {"dry_run"},
        "network_calls": 0, "accepted_new": 0, "rejected_new": 0, "reject_reasons": {}, "aborted": null});

    let audit_write = |run: &Value, accepted_rows: &[Value], reject_rows: &[Value],
                       accepted_hashes: &HashSet<String>, queue_len: usize| -> Value {
        let mut acc_labels: BTreeMap<String, i64> = BTreeMap::new();
        for r in accepted_rows { if let Some(l) = r["label"].as_str() { *acc_labels.entry(l.into()).or_default() += 1; } }
        let mut rej_reasons: BTreeMap<String, i64> = BTreeMap::new();
        for r in reject_rows { let k = r["reject_reason"].as_str().unwrap_or("?").split(':').next().unwrap_or("?");
            *rej_reasons.entry(k.into()).or_default() += 1; }
        let host = cfg.base_url.split("://").nth(1).unwrap_or("").split('/').next().unwrap_or("").split(':').next().unwrap_or("");
        let audit = json!({
            "validator_version": VALIDATOR_VERSION,
            "lane": lane.name, "selector": lane.selector.name(),
            "updated_at": utcnow(),
            "snapshots": {"path": opts.snapshots.to_string_lossy(), "sha256": sha256_file(&opts.snapshots),
                "rows": rows.len(), "label_counts": label_counts, "input_duplicates_dropped": input_dupes},
            "target_accepted": opts.target, "accepted_total": accepted_hashes.len(),
            "accepted_label_counts": acc_labels, "rejects_total": reject_rows.len(),
            "reject_reasons_total": rej_reasons,
            "snapshots_exhausted_attempts": exhausted,
            "snapshots_remaining_eligible": queue_len,
            "torn_lines_dropped": torn_a + torn_r,
            "courtesy_seconds": opts.courtesy_s, "max_attempts_per_snapshot": opts.max_attempts,
            "provider": {"env_present": cfg.env_present, "model": if cfg.model.is_empty() { Value::Null } else { json!(cfg.model) },
                "style": cfg.style, "base_host": if host.is_empty() { Value::Null } else { json!(host) }},
            "prompt_template_sha256": sha256_text(&prompt_for("<SNAP>", "FLAT")),
            "estimated_time": time_estimates(opts.target, opts.courtesy_s),
            "last_run": run,
        });
        write_json_atomic(&audit_path, &audit);
        if opts.live {
            write_json_atomic(&checkpoint_path, &json!({"updated_at": audit["updated_at"],
                "accepted_total": accepted_hashes.len(), "target_accepted": opts.target,
                "slice_file": slice_name, "last_run": run}));
        }
        audit
    };

    if !opts.live {
        let audit = audit_write(&run, &accepted_rows, &reject_rows, &accepted_hashes, queue.len());
        println!("[dry-run] lane={} selector={} snapshots={} labels={:?} input_dupes={}", lane.name, lane.selector.name(), rows.len(), label_counts, input_dupes);
        println!("[dry-run] already_accepted={} eligible_queue={} exhausted={} target={} max_calls={:?}", accepted_hashes.len(), queue.len(), exhausted, opts.target, max_calls);
        println!("[dry-run] provider env present: {} (zero network calls made)", py_dumps(&Value::Object(cfg.env_present.clone())));
        println!("[dry-run] first prompt sha256={}", queue.first().map(|r| sha256_text(&prompt_for(&r.snapshot, &r.label))).unwrap_or_else(|| "n/a".into()));
        println!("[dry-run] audit written: {}", audit_path.display());
        println!("{}", py_dumps_indent2(&sort_value(&audit["estimated_time"])));
        return Ok(0);
    }

    let _lock = RunLock::acquire(opts.out_dir.join(format!(".generate_{}.lock", lane.name)))?;
    let mut qi = 0usize;
    while (accepted_hashes.len() as i64) < opts.target && qi < queue.len()
        && max_calls.map_or(true, |m| run["network_calls"].as_i64().unwrap_or(0) < m) {
        let row = queue[qi].clone(); qi += 1;
        let prompt = prompt_for(&row.snapshot, &row.label);
        if run["network_calls"].as_i64().unwrap_or(0) > 0 {
            std::thread::sleep(Duration::from_secs_f64(opts.courtesy_s));
        }
        run["network_calls"] = json!(run["network_calls"].as_i64().unwrap_or(0) + 1);
        let (served, trace) = match call_teacher(&cfg, &prompt, opts.max_retries, opts.courtesy_s) {
            Ok(v) => v,
            Err(e) => {
                let rej = json!({"orig_index": row.orig_index, "ts": row.ts, "label": row.label,
                    "snapshot_sha256": row.hash, "prompt_sha256": sha256_text(&prompt),
                    "reject_reason": e.reason, "at": utcnow()});
                append_jsonl(&rejects_path, &rej); reject_rows.push(rej);
                run["rejected_new"] = json!(run["rejected_new"].as_i64().unwrap_or(0) + 1);
                let key = e.reason.clone();
                let cur = run["reject_reasons"].get(&key).and_then(|v| v.as_i64()).unwrap_or(0);
                run["reject_reasons"][key] = json!(cur + 1);
                audit_write(&run, &accepted_rows, &reject_rows, &accepted_hashes, queue.len());
                if e.status == Some(429) {
                    run["aborted"] = json!("rate_limited_429");
                    audit_write(&run, &accepted_rows, &reject_rows, &accepted_hashes, queue.len());
                    eprintln!("ABORTED lane {}: provider 429; checkpoint kept, resume manually later.", lane.name);
                    return Ok(3);
                }
                continue;
            }
        };
        *attempts.entry(row.hash.clone()).or_default() += 1;
        let attempt_n = attempts[&row.hash];
        let mut reason = validate(&trace, &row.snapshot, &row.label, served.as_deref(),
            Some(&cfg.model), opts.allow_prefix);
        let completion_hash = sha256_text(trace.trim());
        if reason.is_none() && completion_hashes.contains(&completion_hash) {
            reason = Some("duplicate_completion".into());
        }
        if reason.is_none() {
            let accepted = json!({"orig_index": row.orig_index,
                "text": format!("{INSTRUCTION}\n{}\nResponse: {}", row.snapshot, trace.trim()),
                "label": row.label, "ts": row.ts, "snapshot_sha256": row.hash,
                "prompt_sha256": sha256_text(&prompt), "completion_sha256": completion_hash,
                "teacher_model": served.clone().unwrap_or_else(|| cfg.model.clone()),
                "attempt": attempt_n, "generated_at": utcnow()});
            append_jsonl(&slice_path, &accepted); accepted_rows.push(accepted);
            accepted_hashes.insert(row.hash.clone()); completion_hashes.insert(completion_hash);
            run["accepted_new"] = json!(run["accepted_new"].as_i64().unwrap_or(0) + 1);
        } else {
            let reason = reason.unwrap();
            let rej = json!({"orig_index": row.orig_index, "ts": row.ts, "label": row.label,
                "snapshot_sha256": row.hash, "prompt_sha256": sha256_text(&prompt),
                "completion_sha256": completion_hash, "reject_reason": reason,
                "attempt": attempt_n, "teacher_model": served, "at": utcnow()});
            append_jsonl(&rejects_path, &rej); reject_rows.push(rej);
            run["rejected_new"] = json!(run["rejected_new"].as_i64().unwrap_or(0) + 1);
            let key = reason.split(':').next().unwrap_or("?").to_string();
            let cur = run["reject_reasons"].get(&key).and_then(|v| v.as_i64()).unwrap_or(0);
            run["reject_reasons"][key] = json!(cur + 1);
            if attempt_n < opts.max_attempts { queue.push(row); }
        }
        audit_write(&run, &accepted_rows, &reject_rows, &accepted_hashes, queue.len());
    }
    run["finished_at"] = json!(utcnow());
    audit_write(&run, &accepted_rows, &reject_rows, &accepted_hashes, queue.len());
    println!("lane={} mode={} calls={} accepted_new={} accepted_total={}/{} rejected_new={} reasons={}",
        lane.name, run["mode"].as_str().unwrap_or(""), run["network_calls"], run["accepted_new"],
        accepted_hashes.len(), opts.target, run["rejected_new"], py_dumps(&run["reject_reasons"]));
    Ok(0)
}

pub fn self_test() -> i32 {
    let snap = "Snapshot 2026-08-11 13:36 UTC: spot close 75.7500 USDT. Past spot returns 15m -0.145%, 60m -0.184%, 240m +0.053%, 1440m -1.097%. Realised volatility 60m +0.040%; ATR14 +0.075%; Bollinger width +0.231%; RSI14 35.1; EMA12-26 spread -0.034%.";
    let good = "Momentum is weak: the 60m return is -0.184% and the 1440m return is -1.097%, with RSI14 at 35.1 and a negative EMA12-26 spread of -0.034%. Volatility is compressed, with realised volatility at +0.040% and ATR14 at +0.075%, so the typical move is far below the 0.63% round-trip hurdle (0.53% cost plus 0.10% slippage buffer). There is no qualifying uptrend edge here, and a long entry would need an unusually large move just to cover costs. Staying flat avoids a cost-losing entry while trend and volatility remain weak.\nDecision: FLAT";
    let cases: Vec<(&str, String, &str, Option<&str>)> = vec![
        ("valid", good.into(), "FLAT", None),
        ("rounding_ok", good.replace("-0.145%", "-0.15%").replace("60m return is -0.184%", "60m return is -0.18%"), "FLAT", None),
        ("label_mismatch", good.replace("Decision: FLAT", "Decision: LONG"), "FLAT", Some("label_mismatch")),
        ("missing_decision", good.replace("\nDecision: FLAT", ""), "FLAT", Some("missing_or_extra_decision")),
        ("extra_decision", format!("{good}\nDecision: FLAT"), "FLAT", Some("missing_or_extra_decision")),
        ("decision_not_final", format!("{good}\nPaper only."), "FLAT", Some("decision_not_final_line")),
        ("invented_pct", good.replace("0.63%", "0.85%"), "FLAT", Some("invented_numbers")),
        ("invented_range", good.replace("far below", "around 0.20-0.25%, far below"), "FLAT", Some("invented_numbers")),
        ("invented_price", good.replace("Staying flat", "Support at 71.20. Staying flat"), "FLAT", Some("invented_numbers")),
        ("future_will_rise", good.replace("Staying flat", "Price will rise. Staying flat"), "FLAT", Some("future_language")),
        ("future_guaranteed", good.replace("Staying flat", "A bounce is guaranteed. Staying flat"), "FLAT", Some("future_language")),
        ("format_fence", format!("```\n{good}\n```"), "FLAT", Some("format_fail")),
        ("too_short", "Weak trend, costs too high.\nDecision: FLAT".into(), "FLAT", Some("format_fail")),
        ("forbidden_short", good.replace("Staying flat", "Better to go short. Staying flat"), "FLAT", Some("format_fail")),
    ];
    let mut failures = 0;
    for (name, trace, label, expect) in &cases {
        let got = validate(trace, snap, label, None, None, false);
        let ok = match expect { None => got.is_none(), Some(e) => got.as_deref().map_or(false, |g| g.starts_with(e)) };
        println!("{} {}: {}", if ok {"PASS"} else {"FAIL"}, name, got.as_deref().unwrap_or("None"));
        if !ok { failures += 1; }
    }
    let got = validate(good, snap, "FLAT", Some("other-model"), Some("teacher-x"), false);
    let ok = got.as_deref().map_or(false, |g| g.starts_with("served_model_mismatch"));
    println!("{} served_model_mismatch: {}", if ok {"PASS"} else {"FAIL"}, got.as_deref().unwrap_or("None"));
    if !ok { failures += 1; }
    let p = prompt_for(snap, "FLAT").to_lowercase();
    let ok = !p.contains("fwd") && !p.contains("mfe");
    println!("{} prompt_has_no_forward_fields", if ok {"PASS"} else {"FAIL"});
    if !ok { failures += 1; }
    println!("self-test: {}/{} passed", cases.len()+2-failures, cases.len()+2);
    if failures > 0 { 1 } else { 0 }
}
