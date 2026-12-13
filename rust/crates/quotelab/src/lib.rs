//! Rust port of solana_bot_live/quotelab/quotelog.js (251 LOC, Phase 15).
//! READ-ONLY forever: only GET Jupiter quote / quote-only order (no taker)
//! and Binance Vision klines. No wallet, no keys, no POST, no signing.
//! Parity rule: output must match JS on fixtures before replacing hourly run.

use serde_json::{json, Map, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const SOL_MINT: &str = "So11111111111111111111111111111111111111112";
pub const USDC_MINT: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
pub const TRADE_SOL: f64 = 0.05;
pub const TRADE_LAMPORTS: &str = "50000000";
pub const SLIPPAGE_BPS: u32 = 50;
pub const V1_BASE: &str = "https://lite-api.jup.ag/swap/v1";
pub const V2_BASE: &str = "https://api.jup.ag/swap/v2";
pub const BINANCE: &str = "https://data-api.binance.vision";

pub fn default_log_file() -> PathBuf {
    if let Ok(p) = std::env::var("QUOTELAB_LOG_FILE") { return PathBuf::from(p); }
    home().join("workspace/solana_bot_live/quotelab/logs/quote_samples.jsonl")
}
pub fn default_analysis_file() -> PathBuf {
    if let Ok(p) = std::env::var("QUOTELAB_ANALYSIS_FILE") { return PathBuf::from(p); }
    home().join("workspace/solana_bot_live/quotelab/logs/quote_analysis.json")
}
fn home() -> PathBuf { PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())) }

/// JS Number.prototype.toFixed then unary + : round half up (ties to larger n)
/// on the exact binary value, as closely as f64 scaling allows.
pub fn js_round(x: f64, digits: u32) -> f64 {
    if !x.is_finite() || x == 0.0 { return x; }
    // Exact decimal expansion of the binary value, then JS toFixed rule:
    // sign extracted, magnitude rounded, ties choose the larger magnitude.
    let s = format!("{:.60}", x.abs());
    let (int_part, frac) = s.split_once('.').unwrap();
    let d = digits as usize;
    let keep: String = frac.chars().take(d).collect();
    let next = frac.chars().nth(d).unwrap_or('0');
    let mut scaled: Vec<u8> = format!("{}{}", int_part, keep).bytes().collect();
    if next >= '5' {
        let mut i = scaled.len();
        loop {
            if i == 0 { scaled.insert(0, b'1'); break; }
            i -= 1;
            if scaled[i] == b'9' { scaled[i] = b'0'; } else { scaled[i] += 1; break; }
        }
    }
    let scaled = String::from_utf8(scaled).unwrap();
    let (ip, fp) = scaled.split_at(scaled.len() - d);
    let out: f64 = format!("{}.{}", if ip.is_empty() { "0" } else { ip }, fp).parse().unwrap_or(0.0);
    if x < 0.0 { -out } else { out }
}

/// JS JSON number: integral floats serialise without ".0".
pub fn jn(x: f64) -> Value {
    if x == x.trunc() && x.abs() < 9007199254740992.0 {
        json!(x as i64)
    } else {
        json!(x)
    }
}

/// JS number -> string for the small magnitudes used in verdict text.
pub fn js_num(x: f64) -> String {
    if x == x.trunc() && x.abs() < 1e21 { format!("{}", x as i64) } else { format!("{}", x) }
}

fn num(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => s.parse::<f64>().unwrap_or(f64::NAN),
        Value::Bool(b) => if *b { 1.0 } else { 0.0 },
        Value::Null => 0.0,
        _ => f64::NAN,
    }
}
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|x| x != 0.0 && !x.is_nan()).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}
fn or_null(v: Option<&Value>) -> Value {
    if truthy(v) { v.unwrap().clone() } else { Value::Null }
}

pub fn route_summary(route_plan: &Value) -> Value {
    let arr = match route_plan.as_array() { Some(a) => a, None => return json!([]) };
    let hops: Vec<Value> = arr.iter().map(|hop| {
        let swap = hop.get("swapInfo");
        let label = swap.and_then(|s| s.get("label")).filter(|v| truthy(Some(v)))
            .or_else(|| hop.get("label").filter(|v| truthy(Some(v))))
            .cloned().unwrap_or_else(|| json!("unknown"));
        let percent = hop.get("percent").filter(|v| !v.is_null()).cloned().unwrap_or(Value::Null);
        let mut m = Map::new();
        m.insert("label".into(), label);
        m.insert("percent".into(), percent);
        // JS: swapInfo ? swapInfo.inAmount : null — undefined fields drop from JSON.
        match swap {
            None => { m.insert("inAmount".into(), Value::Null); m.insert("outAmount".into(), Value::Null); }
            Some(s) => {
                if let Some(v) = s.get("inAmount") { m.insert("inAmount".into(), v.clone()); }
                if let Some(v) = s.get("outAmount") { m.insert("outAmount".into(), v.clone()); }
            }
        }
        Value::Object(m)
    }).collect();
    Value::Array(hops)
}

pub fn parse_quote(data: &Value, engine: &str, direction: &str, mid_usd: Option<f64>) -> Value {
    let in_amt = num(&data["inAmount"]);
    let out_amt = num(&data["outAmount"]);
    let implied = if direction == "sell" {
        (out_amt / 1e6) / (in_amt / 1e9)
    } else {
        (in_amt / 1e6) / (out_amt / 1e9)
    };
    let slippage = mid_usd.filter(|m| *m != 0.0).map(|mid| {
        let s = if direction == "sell" {
            (mid - implied) / mid * 10000.0
        } else {
            (implied - mid) / mid * 10000.0
        };
        js_round(s, 2)
    });
    let routes = route_summary(&data["routePlan"]);
    let labels: Vec<Value> = routes.as_array().unwrap().iter()
        .map(|h| h["label"].clone()).collect();
    let mut m = Map::new();
    m.insert("engine".into(), json!(engine));
    m.insert("direction".into(), json!(direction));
    m.insert("inAmount".into(), data["inAmount"].clone());
    m.insert("outAmount".into(), data["outAmount"].clone());
    m.insert("otherAmountThreshold".into(), or_null(data.get("otherAmountThreshold")));
    m.insert("priceImpactPct".into(), match data.get("priceImpactPct") {
        Some(v) if !v.is_null() => jn(num(v)), _ => Value::Null });
    m.insert("swapMode".into(), or_null(data.get("swapMode")));
    m.insert("platformFee".into(), or_null(data.get("platformFee")));
    m.insert("feeBps".into(), match data.get("feeBps") {
        Some(v) if !v.is_null() => jn(num(v)), _ => Value::Null });
    m.insert("routePlan".into(), routes);
    m.insert("routeLabels".into(), Value::Array(labels));
    m.insert("impliedSolUsd".into(), jn(js_round(implied, 6)));
    m.insert("binanceMidUsd".into(), mid_usd.map(jn).unwrap_or(Value::Null));
    m.insert("slippageBpsVsMid".into(), slippage.map(jn).unwrap_or(Value::Null));
    Value::Object(m)
}

pub struct CurlResult { pub ok: bool, pub http: Option<i64>, pub data: Option<Value>, pub error: Option<String> }

pub fn curl_json(url: &str, timeout_sec: u32) -> CurlResult {
    let out = Command::new("curl")
        .args(["-s", "-m", &timeout_sec.to_string(), "-w", "\n%{http_code}", url])
        .output();
    match out {
        Err(e) => CurlResult { ok: false, http: None, data: None, error: Some(format!("curl: {}", e)) },
        Ok(o) => {
            let stdout = String::from_utf8_lossy(&o.stdout).into_owned();
            if !o.status.success() && stdout.is_empty() {
                return CurlResult { ok: false, http: None, data: None,
                    error: Some(format!("curl: exit {}", o.status.code().unwrap_or(-1))) };
            }
            let nl = stdout.rfind('\n').unwrap_or(0);
            let (body, code_s) = stdout.split_at(nl);
            let code: i64 = code_s.trim().parse().unwrap_or(0);
            match serde_json::from_str::<Value>(body) {
                Ok(data) => CurlResult { ok: (200..300).contains(&code), http: Some(code), data: Some(data), error: None },
                Err(_) => CurlResult { ok: false, http: Some(code), data: None,
                    error: Some(format!("non_json: {}", &body.chars().take(200).collect::<String>())) },
            }
        }
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// ISO-8601 UTC with millis, JS Date.toISOString() format.
pub fn iso_utc(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86400);
    let sod = secs.rem_euclid(86400);
    let (h, mi, s) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    // civil from days (Howard Hinnant algorithm)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = if mo <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", yr, mo, d, h, mi, s, millis)
}

fn binance_mid() -> (Option<f64>, Option<Value>, Option<String>) {
    let r = curl_json(&format!("{}/api/v3/klines?symbol=SOLUSDT&interval=1m&limit=2", BINANCE), 20);
    let arr = r.data.as_ref().and_then(|d| d.as_array()).filter(|a| !a.is_empty());
    if !r.ok || arr.is_none() {
        return (None, None, Some(r.error.unwrap_or_else(|| format!("http_{}", r.http.unwrap_or(0)))));
    }
    let k = &arr.unwrap()[arr.unwrap().len() - 1];
    (Some(num(&k[4])), Some(k[0].clone()), None)
}

fn quote(engine: &str, direction: &str, amount: &str) -> Result<Value, (String, Option<i64>)> {
    let (input, output) = if direction == "sell" { (SOL_MINT, USDC_MINT) } else { (USDC_MINT, SOL_MINT) };
    let url = if engine == "v1" {
        format!("{}/quote?inputMint={}&outputMint={}&amount={}&slippageBps={}", V1_BASE, input, output, amount, SLIPPAGE_BPS)
    } else {
        // NO taker param -> quote-only; never /execute.
        format!("{}/order?inputMint={}&outputMint={}&amount={}", V2_BASE, input, output, amount)
    };
    let r = curl_json(&url, 20);
    if !r.ok {
        Err((r.error.unwrap_or_else(|| format!("http_{}", r.http.unwrap_or(0))), r.http))
    } else {
        Ok(r.data.unwrap())
    }
}

fn append_log(log_file: &Path, rec: &Value) -> std::io::Result<()> {
    if let Some(parent) = log_file.parent() { fs::create_dir_all(parent)?; }
    let mut f = fs::OpenOptions::new().create(true).append(true).open(log_file)?;
    writeln!(f, "{}", serde_json::to_string(rec).unwrap())
}

pub fn sample_cycle(cycle_idx: i64, with_v2: bool, log_file: &Path) -> Value {
    let start = Instant::now();
    let ts_start = now_ms();
    let (mid, candle_open, binance_err) = binance_mid();
    let mut quotes: Vec<Value> = Vec::new();
    let mut errors: Vec<Value> = Vec::new();
    let mut round_trip: Option<Value> = None;
    match quote("v1", "sell", TRADE_LAMPORTS) {
        Err((e, http)) => errors.push(json!({"engine":"v1","direction":"sell","error":e,
            "http": http.map(|h| json!(h)).unwrap_or(Value::Null)})),
        Ok(sell_data) => {
            quotes.push(parse_quote(&sell_data, "v1", "sell", mid));
            let buy_amt = sell_data["outAmount"].as_str().unwrap_or("").to_string();
            match quote("v1", "buy", &buy_amt) {
                Err((e, http)) => errors.push(json!({"engine":"v1","direction":"buy","error":e,
                    "http": http.map(|h| json!(h)).unwrap_or(Value::Null)})),
                Ok(buy_data) => {
                    let mut bq = parse_quote(&buy_data, "v1", "buy", mid);
                    bq.as_object_mut().unwrap().insert("pairedWithSellOutAmount".into(), json!(buy_amt));
                    quotes.push(bq);
                    let out_sol = num(&buy_data["outAmount"]) / 1e9;
                    let buy_amt_num: f64 = buy_amt.parse().unwrap_or(f64::NAN);
                    let mut rt = Map::new();
                    rt.insert("inSol".into(), jn(TRADE_SOL));
                    rt.insert("usdcMid".into(), jn(buy_amt_num / 1e6));
                    rt.insert("outSol".into(), jn(out_sol));
                    rt.insert("costPct".into(), jn(js_round((1.0 - out_sol / TRADE_SOL) * 100.0, 4)));
                    rt.insert("costBps".into(), jn(js_round((1.0 - out_sol / TRADE_SOL) * 10000.0, 1)));
                    round_trip = Some(Value::Object(rt));
                }
            }
        }
    }
    if with_v2 {
        match quote("v2", "sell", TRADE_LAMPORTS) {
            Err((e, http)) => errors.push(json!({"engine":"v2","direction":"sell","error":e,
                "http": http.map(|h| json!(h)).unwrap_or(Value::Null)})),
            Ok(data) => quotes.push(parse_quote(&data, "v2", "sell", mid)),
        }
    }
    let mut m = Map::new();
    m.insert("type".into(), json!("cycle"));
    m.insert("cycle".into(), json!(cycle_idx));
    m.insert("ts".into(), json!(iso_utc(ts_start)));
    m.insert("tsMs".into(), json!(ts_start));
    m.insert("tradeSol".into(), jn(TRADE_SOL));
    m.insert("binanceMidUsd".into(), mid.map(jn).unwrap_or(Value::Null));
    m.insert("binanceCandleOpenTime".into(), candle_open.filter(|v| truthy(Some(v))).unwrap_or(Value::Null));
    m.insert("binanceError".into(), binance_err.map(|e| json!(e)).unwrap_or(Value::Null));
    m.insert("quotes".into(), Value::Array(quotes));
    m.insert("errors".into(), Value::Array(errors));
    if let Some(rt) = round_trip { m.insert("roundTrip".into(), rt); }
    m.insert("durationMs".into(), json!(start.elapsed().as_millis() as i64));
    let rec = Value::Object(m);
    let _ = append_log(log_file, &rec);
    rec
}

fn pct(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() { return None; }
    let i = ((p * sorted.len() as f64).floor() as usize).min(sorted.len() - 1);
    Some(sorted[i])
}

pub fn stats(values: &[Option<f64>]) -> Value {
    let mut v: Vec<f64> = values.iter().flatten().cloned().filter(|x| x.is_finite()).collect();
    if v.is_empty() { return Value::Null; }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    let mut m = Map::new();
    m.insert("n".into(), json!(v.len()));
    m.insert("min".into(), jn(js_round(v[0], 2)));
    m.insert("median".into(), jn(js_round(pct(&v, 0.5).unwrap(), 2)));
    m.insert("mean".into(), jn(js_round(mean, 2)));
    m.insert("p90".into(), jn(js_round(pct(&v, 0.9).unwrap(), 2)));
    m.insert("max".into(), jn(js_round(v[v.len() - 1], 2)));
    Value::Object(m)
}

fn opt_num(v: &Value) -> Option<f64> {
    if v.is_null() { None } else { Some(num(v)) }
}

pub fn analyse(log_file: &Path, analysis_file: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(log_file).map_err(|e| e.to_string())?;
    let cycles: Vec<Value> = text.trim().split('\n').filter(|l| !l.is_empty())
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|r| r["type"] == "cycle").collect();
    let (mut v1_sell, mut v1_buy, mut v2_sell) = (Vec::new(), Vec::new(), Vec::new());
    let (mut rt_bps, mut impacts) = (Vec::new(), Vec::new());
    let mut route_count: Vec<(String, i64)> = Vec::new();
    let mut error_count = 0i64;
    for c in &cycles {
        error_count += c["errors"].as_array().map(|a| a.len() as i64).unwrap_or(0);
        if let Some(rt) = c.get("roundTrip") { rt_bps.push(opt_num(&rt["costBps"])); }
        for q in c["quotes"].as_array().cloned().unwrap_or_default() {
            if !q["priceImpactPct"].is_null() {
                impacts.push(Some(num(&q["priceImpactPct"]).abs() * 100.0));
            }
            let labels: Vec<String> = q["routeLabels"].as_array().cloned().unwrap_or_default()
                .iter().map(|l| l.as_str().unwrap_or("").to_string()).collect();
            let key = if labels.is_empty() { "none".to_string() } else { labels.join(" -> ") };
            match route_count.iter_mut().find(|(k, _)| *k == key) {
                Some(e) => e.1 += 1, None => route_count.push((key, 1)),
            }
            if q["engine"] == "v1" && q["direction"] == "sell" { v1_sell.push(q.clone()); }
            if q["engine"] == "v1" && q["direction"] == "buy" { v1_buy.push(q.clone()); }
            if q["engine"] == "v2" { v2_sell.push(q.clone()); }
        }
    }
    // JS Object.entries sort by n desc is stable in V8 for ties (insertion order).
    let mut routes = route_count.clone();
    routes.sort_by(|a, b| b.1.cmp(&a.1));
    let rt_stats = stats(&rt_bps);
    let rt_pct: Vec<Option<f64>> = rt_bps.iter().map(|x| x.map(|v| v / 100.0)).collect();
    let slip = |qs: &[Value]| stats(&qs.iter().map(|q| opt_num(&q["slippageBpsVsMid"])).collect::<Vec<_>>());
    let implied = |qs: &[Value]| stats(&qs.iter().map(|q| opt_num(&q["impliedSolUsd"])).collect::<Vec<_>>());
    let mut out = Map::new();
    out.insert("generatedAt".into(), json!(iso_utc(now_ms())));
    out.insert("cycles".into(), json!(cycles.len()));
    out.insert("totalErrors".into(), json!(error_count));
    out.insert("window".into(), if cycles.is_empty() { Value::Null } else {
        json!({"first": cycles[0]["ts"], "last": cycles[cycles.len() - 1]["ts"]}) });
    out.insert("roundTripCostBps".into(), rt_stats.clone());
    out.insert("roundTripCostPct".into(), stats(&rt_pct));
    out.insert("priceImpactAbsPct".into(), stats(&impacts));
    let mut s = Map::new();
    s.insert("v1Sell".into(), slip(&v1_sell));
    s.insert("v1Buy".into(), slip(&v1_buy));
    s.insert("v2Sell".into(), slip(&v2_sell));
    out.insert("slippageVsMidBps".into(), Value::Object(s));
    let mut im = Map::new();
    im.insert("v1Sell".into(), implied(&v1_sell));
    im.insert("v2Sell".into(), implied(&v2_sell));
    im.insert("binanceMid".into(), stats(&cycles.iter().map(|c| opt_num(&c["binanceMidUsd"])).collect::<Vec<_>>()));
    out.insert("impliedSolUsd".into(), Value::Object(im));
    out.insert("routes".into(), Value::Array(routes.iter()
        .map(|(route, n)| json!({"route": route, "n": n})).collect()));
    out.insert("deskAssumption".into(), json!({"conservativeRtPct": 0.53, "legacyStressRtPct": 5.2}));
    let mut verdict = Value::Null;
    if let Some(med) = rt_stats.get("median").and_then(|v| v.as_f64()) {
        let med_pct = med / 100.0;
        verdict = json!(if med_pct < 0.53 {
            format!("Desk conservative 0.53% OVER-estimates the quoted round-trip: measured median RT {} bps ({}%).", js_num(med), js_num(med_pct))
        } else {
            format!("Desk conservative 0.53% UNDER-estimates: measured median RT {} bps ({}%).", js_num(med), js_num(med_pct))
        });
    }
    out.insert("verdict".into(), verdict);
    let out = Value::Object(out);
    if let Some(parent) = analysis_file.parent() { let _ = fs::create_dir_all(parent); }
    fs::write(analysis_file, serde_json::to_string_pretty(&out).unwrap()).map_err(|e| e.to_string())?;
    Ok(out)
}

pub fn sample(minutes: f64, interval_sec: f64, log_file: &Path) {
    let deadline = Instant::now() + Duration::from_millis((minutes * 60_000.0) as u64);
    let (mut cycle, mut failures) = (0i64, 0i64);
    println!("sampling for {} min every ~{}s -> {}", js_num(minutes), js_num(interval_sec), log_file.display());
    while Instant::now() < deadline {
        let t0 = Instant::now();
        cycle += 1;
        let rec = sample_cycle(cycle, cycle == 1, log_file);
        let rt = rec.get("roundTrip").map(|r| format!("{}bps", js_num(num(&r["costBps"]))))
            .unwrap_or_else(|| "RT n/a".into());
        let errs = rec["errors"].as_array().map(|a| a.len()).unwrap_or(0);
        println!("cycle {} mid={} rt={} errors={}", cycle,
            if rec["binanceMidUsd"].is_null() { "null".into() } else { js_num(num(&rec["binanceMidUsd"])) },
            rt, errs);
        if errs > 0 { failures += 1; }
        let elapsed = t0.elapsed().as_millis() as f64;
        let wait = interval_sec * 1000.0 - elapsed;
        if wait > 0.0 && Instant::now() < deadline {
            let remain = deadline.saturating_duration_since(Instant::now());
            std::thread::sleep(Duration::from_millis(wait as u64).min(remain));
        }
        if Instant::now() >= deadline { break; }
    }
    println!("done: {} cycles, {} with errors", cycle, failures);
}
