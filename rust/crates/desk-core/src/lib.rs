//! Rust port of the desk/ core JS (716 LOC): config, execution, risk2,
//! jupiter, locks, strategy, rpc, gate, stateio, logger. Phase 4, dry-run only.
//! NO signing, NO sending, NO live swap: network/send paths are request builders
//! or refusals. Frozen gates/costs/ledger semantics preserved exactly; parity
//! fixtures in tests/fixtures/golden.json generated from the JS originals.

use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

// ---------- JS compat ----------
pub fn js_round(x: f64, digits: u32) -> f64 {
    if !x.is_finite() || x == 0.0 { return x; }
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
pub fn jn(x: f64) -> Value {
    if x.is_finite() && x == x.trunc() && x.abs() < 9007199254740992.0 { json!(x as i64) } else { json!(x) }
}
pub fn num_of(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => s.parse::<f64>().unwrap_or(f64::NAN),
        Some(Value::Bool(b)) => if *b { 1.0 } else { 0.0 },
        Some(Value::Null) => 0.0,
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
fn or_null(v: Option<&Value>) -> Value { if truthy(v) { v.unwrap().clone() } else { Value::Null } }
pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}
/// ISO-8601 UTC from epoch ms (JS Date.toISOString shape).
pub fn iso_utc(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", y, m, d, tod / 3600, (tod % 3600) / 60, tod % 60, millis)
}
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

// ---------- config.js ----------
#[derive(Clone, Debug)]
pub struct Config {
    pub network: String, pub rpc_url: String, pub dry_run: bool, pub live: bool,
    pub jupiter_base: String, pub jup_api_key: String,
    pub total_capital_sol: f64, pub max_trade_sol: f64, pub max_open_positions: i64,
    pub max_daily_loss_sol: f64, pub max_total_loss_sol: f64, pub fee_reserve_sol: f64,
    pub min_liquidity_usd: f64, pub slippage_bps: i64, pub max_price_impact_pct: f64,
    pub est_tx_fee_sol: f64, pub entry_h1_pct: f64, pub take_profit_pct: f64,
    pub stop_loss_pct: f64, pub max_hold_cycles: i64, pub jev_p_cutoff: f64,
    pub check_interval_ms: i64, pub kill_file: PathBuf, pub use_jupiter_v2: bool,
    pub jupiter_v1_fallback: bool, pub jupiter_v2_base: String, pub quote_max_age_ms: i64,
    pub max_quote_divergence_pct: f64, pub max_priority_fee_lamports: i64,
    pub confirm_timeout_ms: i64, pub confirm_poll_ms: i64, pub rpc_urls: Vec<String>,
    pub intent_file: PathBuf, pub breaker_file: PathBuf, pub session_file: PathBuf,
    pub funding_watch_file: PathBuf, pub dd_warn_pct: f64, pub dd_halt_pct: f64,
    pub strategy_max_dd_pct: f64, pub vol_target_enabled: bool, pub vol_target_pct: f64,
    pub session_max_consec_losses: i64, pub session_daily_loss_pct: f64,
    pub snapshot_max_age_ms: i64, pub min_gate_trades: i64, pub arm_file: PathBuf,
    pub override_ack_file: PathBuf, pub override_strategy: String, pub state_dir: PathBuf,
    pub log_file: PathBuf, pub paper_log_file: PathBuf, pub gate_file: PathBuf,
    pub base_dir: PathBuf,
}
fn env_num(env: &HashMap<String, String>, name: &str, def: f64) -> Result<f64, String> {
    match env.get(name) {
        None => Ok(def),
        Some(v) if v.is_empty() => Ok(def),
        Some(v) => {
            // JS Number(): trims, "" handled above, hex etc. approximated by parse
            let n: f64 = v.trim().parse().unwrap_or(f64::NAN);
            if !n.is_finite() || n < 0.0 { Err(format!("Invalid {}", name)) } else { Ok(n) }
        }
    }
}
fn env_bool(env: &HashMap<String, String>, name: &str, def: bool) -> Result<bool, String> {
    match env.get(name) {
        None => Ok(def),
        Some(v) if v.is_empty() => Ok(def),
        Some(v) => match v.trim().to_lowercase().as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(format!("Invalid boolean for {}: {} (expected exactly \"true\" or \"false\")", name, serde_json::to_string(v).unwrap())),
        },
    }
}
impl Config {
    pub fn from_env(env: &HashMap<String, String>, base_dir: &Path) -> Result<Config, String> {
        let get = |k: &str| env.get(k).cloned().unwrap_or_default();
        let network = { let n = get("NETWORK"); if n.is_empty() { "devnet".into() } else { n } };
        if network != "devnet" && network != "mainnet-beta" {
            return Err(format!("Unsupported NETWORK: {}", network));
        }
        let total = env_num(env, "TOTAL_CAPITAL_SOL", 0.076)?;
        let jup_key = get("JUP_API_KEY");
        let join = |parts: &[&str]| { let mut p = base_dir.to_path_buf(); for x in parts { p.push(x); } p };
        Ok(Config {
            rpc_url: { let r = get("RPC_URL"); if !r.is_empty() { r } else if network == "devnet" { "https://api.devnet.solana.com".into() } else { "https://api.mainnet-beta.solana.com".into() } },
            dry_run: env_bool(env, "DRY_RUN", true)?, live: env_bool(env, "LIVE", false)?,
            jupiter_base: if jup_key.is_empty() { "https://lite-api.jup.ag".into() } else { "https://api.jup.ag".into() },
            jup_api_key: jup_key, network,
            total_capital_sol: total,
            max_trade_sol: env_num(env, "MAX_TRADE_SOL", 0.05)?,
            max_open_positions: env_num(env, "MAX_OPEN_POSITIONS", 1.0)?.floor() as i64,
            max_daily_loss_sol: env_num(env, "MAX_DAILY_LOSS_SOL", 0.015)?,
            max_total_loss_sol: env_num(env, "MAX_TOTAL_LOSS_SOL", js_round(total * 0.30, 6))?,
            fee_reserve_sol: env_num(env, "FEE_RESERVE_SOL", 0.01)?,
            min_liquidity_usd: env_num(env, "MIN_LIQUIDITY_USD", 50000.0)?,
            slippage_bps: env_num(env, "SLIPPAGE_BPS", 50.0)?.floor() as i64,
            max_price_impact_pct: env_num(env, "MAX_PRICE_IMPACT_PCT", 2.0)?,
            est_tx_fee_sol: env_num(env, "EST_TX_FEE_SOL", 0.001)?,
            entry_h1_pct: env_num(env, "ENTRY_H1_PCT", 3.0)?,
            take_profit_pct: env_num(env, "TAKE_PROFIT_PCT", 6.0)?,
            stop_loss_pct: env_num(env, "STOP_LOSS_PCT", 3.0)?,
            max_hold_cycles: env_num(env, "MAX_HOLD_CYCLES", 240.0)?.floor() as i64,
            jev_p_cutoff: env_num(env, "JEV_P_CUTOFF", 0.55)?,
            check_interval_ms: env_num(env, "CHECK_INTERVAL_MS", 60000.0)?.floor() as i64,
            kill_file: join(&[&{ let k = get("KILL_FILE"); if k.is_empty() { "KILL".into() } else { k } }]),
            use_jupiter_v2: env_bool(env, "USE_JUPITER_V2", true)?,
            jupiter_v1_fallback: env_bool(env, "JUPITER_V1_FALLBACK", true)?,
            jupiter_v2_base: { let b = get("JUPITER_V2_BASE"); if b.is_empty() { "https://api.jup.ag/swap/v2".into() } else { b } },
            quote_max_age_ms: env_num(env, "QUOTE_MAX_AGE_MS", 5000.0)?.floor() as i64,
            max_quote_divergence_pct: env_num(env, "MAX_QUOTE_DIVERGENCE_PCT", 1.0)?,
            max_priority_fee_lamports: env_num(env, "MAX_PRIORITY_FEE_LAMPORTS", 10000.0)?.floor() as i64,
            confirm_timeout_ms: env_num(env, "CONFIRM_TIMEOUT_MS", 60000.0)?.floor() as i64,
            confirm_poll_ms: env_num(env, "CONFIRM_POLL_MS", 2000.0)?.floor() as i64,
            rpc_urls: get("RPC_URLS").split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
            intent_file: join(&["state", "intents.json"]),
            breaker_file: join(&["state", "equity_breaker.json"]),
            session_file: join(&["state", "session_guard.json"]),
            funding_watch_file: join(&["state", "funding_watch.json"]),
            dd_warn_pct: env_num(env, "DD_WARN_PCT", 15.0)?,
            dd_halt_pct: env_num(env, "DD_HALT_PCT", 30.0)?,
            strategy_max_dd_pct: env_num(env, "STRATEGY_MAX_DD_PCT", 30.0)?,
            vol_target_enabled: env_bool(env, "VOL_TARGET_ENABLED", false)?,
            vol_target_pct: env_num(env, "VOL_TARGET_PCT", 20.0)?,
            session_max_consec_losses: env_num(env, "SESSION_MAX_CONSEC_LOSSES", 3.0)?.floor() as i64,
            session_daily_loss_pct: env_num(env, "SESSION_DAILY_LOSS_PCT", 20.0)?,
            snapshot_max_age_ms: env_num(env, "SNAPSHOT_MAX_AGE_MS", 120000.0)?.floor() as i64,
            min_gate_trades: env_num(env, "MIN_GATE_TRADES", 10.0)?.floor() as i64,
            arm_file: join(&[&{ let k = get("ARM_FILE"); if k.is_empty() { "ARM_LIVE".into() } else { k } }]),
            override_ack_file: join(&[&{ let k = get("OVERRIDE_ACK_FILE"); if k.is_empty() { "OVERRIDE_ACK".into() } else { k } }]),
            override_strategy: get("OVERRIDE_STRATEGY"),
            state_dir: join(&["state"]), log_file: join(&["logs", "trades.jsonl"]),
            paper_log_file: join(&["logs", "paper_trades.jsonl"]),
            gate_file: join(&["state", "backtest_gate.json"]),
            base_dir: base_dir.to_path_buf(),
        })
    }
    pub fn defaults(base_dir: &Path) -> Config { Config::from_env(&HashMap::new(), base_dir).unwrap() }
    /// JSON shape of JS `config` object (jupApiKey omitted by caller if desired).
    pub fn to_json(&self, include_key: bool) -> Value {
        let p = |x: &PathBuf| json!(x.to_string_lossy());
        let mut m = Map::new();
        m.insert("network".into(), json!(self.network));
        m.insert("rpcUrl".into(), json!(self.rpc_url));
        m.insert("dryRun".into(), json!(self.dry_run));
        m.insert("live".into(), json!(self.live));
        m.insert("jupiterBase".into(), json!(self.jupiter_base));
        if include_key { m.insert("jupApiKey".into(), json!(self.jup_api_key)); }
        m.insert("dexScreenerBase".into(), json!("https://api.dexscreener.com"));
        m.insert("coinGeckoBase".into(), json!("https://api.coingecko.com/api/v3"));
        m.insert("totalCapitalSol".into(), jn(self.total_capital_sol));
        m.insert("maxTradeSol".into(), jn(self.max_trade_sol));
        m.insert("maxOpenPositions".into(), json!(self.max_open_positions));
        m.insert("maxDailyLossSol".into(), jn(self.max_daily_loss_sol));
        m.insert("maxTotalLossSol".into(), jn(self.max_total_loss_sol));
        m.insert("feeReserveSol".into(), jn(self.fee_reserve_sol));
        m.insert("minLiquidityUsd".into(), jn(self.min_liquidity_usd));
        m.insert("slippageBps".into(), json!(self.slippage_bps));
        m.insert("maxPriceImpactPct".into(), jn(self.max_price_impact_pct));
        m.insert("estTxFeeSol".into(), jn(self.est_tx_fee_sol));
        m.insert("entryH1Pct".into(), jn(self.entry_h1_pct));
        m.insert("takeProfitPct".into(), jn(self.take_profit_pct));
        m.insert("stopLossPct".into(), jn(self.stop_loss_pct));
        m.insert("maxHoldCycles".into(), json!(self.max_hold_cycles));
        m.insert("jevPCutoff".into(), jn(self.jev_p_cutoff));
        m.insert("checkIntervalMs".into(), json!(self.check_interval_ms));
        m.insert("killFile".into(), p(&self.kill_file));
        m.insert("useJupiterV2".into(), json!(self.use_jupiter_v2));
        m.insert("jupiterV1Fallback".into(), json!(self.jupiter_v1_fallback));
        m.insert("jupiterV2Base".into(), json!(self.jupiter_v2_base));
        m.insert("quoteMaxAgeMs".into(), json!(self.quote_max_age_ms));
        m.insert("maxQuoteDivergencePct".into(), jn(self.max_quote_divergence_pct));
        m.insert("maxPriorityFeeLamports".into(), json!(self.max_priority_fee_lamports));
        m.insert("confirmTimeoutMs".into(), json!(self.confirm_timeout_ms));
        m.insert("confirmPollMs".into(), json!(self.confirm_poll_ms));
        m.insert("rpcUrls".into(), json!(self.rpc_urls));
        m.insert("intentFile".into(), p(&self.intent_file));
        m.insert("breakerFile".into(), p(&self.breaker_file));
        m.insert("sessionFile".into(), p(&self.session_file));
        m.insert("fundingWatchFile".into(), p(&self.funding_watch_file));
        m.insert("ddWarnPct".into(), jn(self.dd_warn_pct));
        m.insert("ddHaltPct".into(), jn(self.dd_halt_pct));
        m.insert("strategyMaxDdPct".into(), jn(self.strategy_max_dd_pct));
        m.insert("volTargetEnabled".into(), json!(self.vol_target_enabled));
        m.insert("volTargetPct".into(), jn(self.vol_target_pct));
        m.insert("sessionMaxConsecLosses".into(), json!(self.session_max_consec_losses));
        m.insert("sessionDailyLossPct".into(), jn(self.session_daily_loss_pct));
        m.insert("snapshotMaxAgeMs".into(), json!(self.snapshot_max_age_ms));
        m.insert("minGateTrades".into(), json!(self.min_gate_trades));
        m.insert("armFile".into(), p(&self.arm_file));
        m.insert("overrideAckFile".into(), p(&self.override_ack_file));
        m.insert("overrideStrategy".into(), json!(self.override_strategy));
        m.insert("stateDir".into(), p(&self.state_dir));
        m.insert("logFile".into(), p(&self.log_file));
        m.insert("paperLogFile".into(), p(&self.paper_log_file));
        m.insert("gateFile".into(), p(&self.gate_file));
        Value::Object(m)
    }
    pub fn kill_switch_on(&self) -> bool { self.kill_file.exists() }
    pub fn round_trip_cost_pct(&self, amount_sol: f64) -> f64 {
        if !(amount_sol > 0.0) { return f64::INFINITY; }
        (2.0 * self.est_tx_fee_sol / amount_sol) * 100.0 + 2.0 * (self.slippage_bps as f64 / 100.0)
    }
    pub fn edge_check(&self, amount_sol: f64, price_impact_pct: f64) -> Value {
        let cost = self.round_trip_cost_pct(amount_sol) + price_impact_pct.abs();
        json!({"ok": cost < self.take_profit_pct, "costPct": jn(js_round(cost, 3)), "edgePct": jn(self.take_profit_pct)})
    }
    pub fn validate_buy(&self, a: &Value) -> Value {
        let g = |k: &str| a.get(k);
        let amount = num_of(g("amountSol"));
        let fail = |r: &str| json!({"ok": false, "reason": r});
        if self.kill_switch_on() { return fail("kill_switch"); }
        if !(amount > 0.0) { return fail("amount_not_positive"); }
        if amount > self.max_trade_sol { return fail("exceeds_MAX_TRADE_SOL"); }
        if amount > self.total_capital_sol - self.fee_reserve_sol { return fail("exceeds_TOTAL_CAPITAL_minus_reserve"); }
        if num_of(g("openPositions")) >= self.max_open_positions as f64 { return fail("exceeds_MAX_OPEN_POSITIONS"); }
        if num_of(g("dailyLossSol")) >= self.max_daily_loss_sol { return fail("exceeds_MAX_DAILY_LOSS_SOL"); }
        if g("totalLossSol").is_some() && num_of(g("totalLossSol")) >= self.max_total_loss_sol { return fail("MAX_TOTAL_LOSS_hit_stop_entirely"); }
        if truthy(g("liquidityUsd")) || matches!(g("liquidityUsd"), Some(Value::Number(_))) {
            if num_of(g("liquidityUsd")) < self.min_liquidity_usd { return fail("below_MIN_LIQUIDITY_USD"); }
        }
        if g("balanceSol").is_some() && num_of(g("balanceSol")) < amount + self.fee_reserve_sol { return fail("insufficient_balance_with_fee_reserve"); }
        let edge = self.edge_check(amount, 0.0);
        if edge["ok"] != json!(true) {
            let mut m = Map::new();
            m.insert("ok".into(), json!(false));
            m.insert("reason".into(), json!("fee_plus_slippage_exceeds_edge"));
            m.insert("costPct".into(), edge["costPct"].clone());
            m.insert("edgePct".into(), edge["edgePct"].clone());
            return Value::Object(m);
        }
        json!({"ok": true})
    }
    pub fn backtest_gate_pass(&self) -> bool {
        let raw = match fs::read_to_string(&self.gate_file) { Ok(r) => r, Err(_) => return false };
        let g: Value = match serde_json::from_str(&raw) { Ok(v) => v, Err(_) => return false };
        if g.get("pass") != Some(&json!(true)) { return false; }
        if !num_of(g.get("sharpe")).is_finite() || !num_of(g.get("t_stat")).is_finite() { return false; }
        if !(num_of(g.get("n_trades")) >= self.min_gate_trades as f64) { return false; }
        let (Some(file), Some(sha)) = (g.get("inputs_file").and_then(|v| v.as_str()), g.get("inputs_sha256").and_then(|v| v.as_str())) else { return false };
        if file.is_empty() || sha.is_empty() { return false; }
        let hist = if Path::new(file).is_absolute() { PathBuf::from(file) } else { self.base_dir.join(file) };
        match fs::read(&hist) { Ok(bytes) => sha256_hex(&bytes) == sha, Err(_) => false }
    }
}

// ---------- stateio.js ----------
pub fn atomic_write_json(file: &Path, obj: &Value) -> std::io::Result<()> {
    if let Some(parent) = file.parent() { fs::create_dir_all(parent)?; }
    let tmp = PathBuf::from(format!("{}.tmp", file.to_string_lossy()));
    fs::write(&tmp, serde_json::to_string_pretty(obj).unwrap())?;
    fs::rename(&tmp, file)
}
pub fn read_json_state(file: &Path) -> Value {
    let raw = match fs::read_to_string(file) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return json!({"status": "missing"}),
        Err(e) => return json!({"status": "corrupt", "error": e.to_string()}),
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(v @ Value::Object(_)) => json!({"status": "ok", "value": v}),
        Ok(_) => json!({"status": "corrupt", "error": "state is not a JSON object"}),
        Err(e) => json!({"status": "corrupt", "error": e.to_string()}),
    }
}

// ---------- logger.js ----------
pub fn redact(obj: &Value) -> Value {
    let Some(map) = obj.as_object() else { return obj.clone() };
    let mut out = Map::new();
    for (k, v) in map {
        let lk = k.to_lowercase();
        if lk.contains("private") || lk.contains("secret") || lk.contains("seed") || lk.contains("mnemonic") {
            out.insert(k.clone(), json!("[REDACTED]"));
        } else { out.insert(k.clone(), v.clone()); }
    }
    Value::Object(out)
}
pub fn log_record(cfg: &Config, event: &str, fields: &Value, ts_ms: i64) -> Value {
    let mut m = Map::new();
    m.insert("ts".into(), json!(iso_utc(ts_ms)));
    m.insert("event".into(), json!(event));
    m.insert("network".into(), json!(cfg.network));
    m.insert("dryRun".into(), json!(cfg.dry_run));
    if let Value::Object(f) = redact(fields) { for (k, v) in f { m.insert(k, v); } }
    Value::Object(m)
}
pub fn log_to_file(cfg: &Config, event: &str, fields: &Value) -> Value {
    let rec = log_record(cfg, event, fields, now_ms());
    if let Some(parent) = cfg.log_file.parent() { let _ = fs::create_dir_all(parent); }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&cfg.log_file) {
        let _ = writeln!(f, "{}", rec);
    }
    rec
}

// ---------- gate.js (frozen thresholds, verbatim) ----------
fn mean(xs: &[f64]) -> f64 { if xs.is_empty() { 0.0 } else { xs.iter().sum::<f64>() / xs.len() as f64 } }
fn stdev(xs: &[f64]) -> f64 {
    if xs.len() < 2 { return 0.0; }
    let m = mean(xs);
    (xs.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (xs.len() - 1) as f64).sqrt()
}
pub fn max_drawdown(curve: &[f64]) -> f64 {
    let (mut peak, mut mdd) = (f64::NEG_INFINITY, 0.0f64);
    for e in curve { peak = peak.max(*e); if peak > 0.0 { mdd = mdd.max((peak - e) / peak); } }
    mdd
}
const DEGENERATE_SD: f64 = 1e-12;
pub fn sharpe(returns: &[f64], ppy: f64) -> f64 {
    if returns.len() < 2 { return 0.0; }
    let sd = stdev(returns);
    if sd < DEGENERATE_SD { 0.0 } else { mean(returns) / sd * ppy.sqrt() }
}
pub fn t_stat(returns: &[f64]) -> f64 {
    if returns.len() < 2 { return 0.0; }
    let sd = stdev(returns);
    if sd < DEGENERATE_SD { 0.0 } else { mean(returns) / (sd / (returns.len() as f64).sqrt()) }
}
pub fn evaluate_gate(trades: &[Value], equity_curve: &[f64], returns_in: Option<&[f64]>, ts_ms: i64) -> Value {
    let derived: Vec<f64>;
    let returns: &[f64] = match returns_in {
        Some(r) => r,
        None => {
            derived = (1..equity_curve.len()).map(|i| if equity_curve[i - 1] != 0.0 { (equity_curve[i] - equity_curve[i - 1]) / equity_curve[i - 1] } else { 0.0 }).collect();
            &derived
        }
    };
    let sh = sharpe(returns, 252.0);
    let mdd = max_drawdown(equity_curve);
    let hit = if trades.is_empty() { 0.0 } else { trades.iter().filter(|t| num_of(t.get("pnl_pct")) > 0.0).count() as f64 / trades.len() as f64 };
    let ts = t_stat(returns);
    let checks = json!({"sharpe": sh > 1.5, "max_drawdown": mdd < 0.15, "hit_rate": hit > 0.55, "t_stat": ts > 2.0, "has_trades": !trades.is_empty()});
    let pass = checks.as_object().unwrap().values().all(|v| *v == json!(true));
    json!({"sharpe": jn(sh), "max_drawdown": jn(mdd), "hit_rate": jn(hit), "t_stat": jn(ts),
           "n_trades": trades.len(), "checks": checks, "pass": pass,
           "evaluated_at": iso_utc(ts_ms),
           "note": "No live trade is allowed unless pass===true. Empty/no history = RED by design."})
}

// ---------- strategy.js ----------
pub fn sigmoid(x: f64) -> f64 { 1.0 / (1.0 + (-x).exp()) }
pub fn entry_signal(snap: Option<&Value>, cfg: &Config) -> Value {
    let price = snap.map(|s| num_of(s.get("price_usd"))).unwrap_or(f64::NAN);
    if snap.is_none() || !(price > 0.0) { return json!({"ok": false, "reason": "no_price"}); }
    if num_of(snap.unwrap().get("chg_1h")) < cfg.entry_h1_pct { return json!({"ok": false, "reason": "weak_momentum"}); }
    json!({"ok": true, "reason": "momentum_breakout"})
}
pub fn exit_check(position: &Value, snap: Option<&Value>, cycle_index: i64, cfg: &Config) -> Option<&'static str> {
    let price = snap.map(|s| num_of(s.get("price_usd"))).unwrap_or(f64::NAN);
    if snap.is_none() || !(price > 0.0) { return None; }
    let ret = (price / num_of(position.get("entryPrice")) - 1.0) * 100.0;
    if ret >= cfg.take_profit_pct { return Some("take_profit"); }
    if ret <= -cfg.stop_loss_pct { return Some("stop_loss"); }
    if cycle_index - num_of(position.get("entryCycle")) as i64 >= cfg.max_hold_cycles { return Some("time_stop"); }
    None
}
pub fn score_all(snap: Option<&Value>) -> Value {
    let nulls = json!({"regime": null, "direction": null, "buying_pressure": null, "setup_quality": null, "risk_state": null});
    let Some(s) = snap else { return nulls };
    for k in ["price_usd", "chg_1h", "chg_24h", "volume_24h", "mcap"] {
        if s.get(k).is_none() || s.get(k) == Some(&Value::Null) { return nulls; }
    }
    let (c1, c24) = (num_of(s.get("chg_1h")), num_of(s.get("chg_24h")));
    let regime = sigmoid((c24.abs() - 6.0) / 2.0) * if (c1 > 0.0) == (c24 > 0.0) { 0.85 } else { 0.35 };
    let direction = sigmoid(c1 * 1.2);
    let mcap = num_of(s.get("mcap"));
    let buying = sigmoid(((if mcap > 0.0 { num_of(s.get("volume_24h")) / mcap } else { 0.0 }) - 0.04) / 0.015);
    let risk = 1.0 - sigmoid((num_of(s.get("day_range_pct")) - 8.0) / 2.0);
    let setup = (0.4 * direction + 0.3 * regime + 0.3 * buying).clamp(0.0, 1.0);
    json!({"regime": jn(regime), "direction": jn(direction), "buying_pressure": jn(buying),
           "setup_quality": jn(setup), "risk_state": jn(risk)})
}
pub fn jev_gate(scores: &Value, cutoff: f64) -> Value {
    let (mut acc, mut tw) = (0.0, 0.0);
    for (q, w) in [("regime", 0.2), ("direction", 0.25), ("buying_pressure", 0.2), ("setup_quality", 0.25), ("risk_state", 0.1)] {
        let p = scores.get(q);
        let pv = num_of(p);
        if p.is_none() || p == Some(&Value::Null) || !(pv >= 0.0 && pv <= 1.0) || pv < cutoff {
            return json!({"fire": false, "pCombined": null, "failed": q});
        }
        acc += w * pv; tw += w;
    }
    json!({"fire": true, "pCombined": if tw != 0.0 { jn(acc / tw) } else { Value::Null }})
}
pub fn decide(snap: Option<&Value>, open_positions: i64, has_position: bool, cycle_index: i64, position: Option<&Value>, cfg: &Config) -> Value {
    if let Some(pos) = position {
        return match exit_check(pos, snap, cycle_index, cfg) {
            Some(e) => json!({"action": "sell", "reason": e}),
            None => json!({"action": "hold", "reason": "in_position"}),
        };
    }
    if open_positions >= cfg.max_open_positions { return json!({"action": "hold", "reason": "max_positions"}); }
    if has_position { return json!({"action": "hold", "reason": "already_long"}); }
    let e = entry_signal(snap, cfg);
    if e["ok"] != json!(true) { return json!({"action": "hold", "reason": e["reason"]}); }
    let scores = score_all(snap);
    let gate = jev_gate(&scores, cfg.jev_p_cutoff);
    if gate["fire"] != json!(true) {
        return json!({"action": "hold", "reason": format!("jev_gate:{}", gate["failed"].as_str().unwrap_or("")), "scores": scores});
    }
    json!({"action": "buy", "reason": e["reason"], "scores": scores, "pCombined": gate["pCombined"]})
}

// ---------- risk2.js ----------
pub fn strategy_dd_gate(max_dd_pct: f64, cap_pct: f64) -> Value {
    let dd = max_dd_pct.abs();
    json!({"pass": dd.is_finite() && dd <= cap_pct, "maxDrawdownPct": jn(dd), "capPct": jn(cap_pct)})
}
pub fn breaker_transition(prev: Option<&Value>, equity_sol: Option<f64>, warn_pct: f64, halt_pct: f64) -> Value {
    if let Some(p) = prev {
        if truthy(p.get("corrupt")) {
            return json!({"peakSol": or_null(p.get("peakSol")).as_f64().map(jn).unwrap_or(json!(0)),
                "equitySol": equity_sol.map(jn).unwrap_or(Value::Null), "ddPct": 100, "level": "halt",
                "halted": true, "corrupt": true,
                "haltReason": p.get("haltReason").cloned().unwrap_or(json!("breaker_state_corrupt"))});
        }
    }
    let prev_peak = prev.map(|p| num_of(p.get("peakSol"))).unwrap_or(0.0);
    let peak = (if prev_peak != 0.0 && !prev_peak.is_nan() { prev_peak } else { 0.0 }).max(equity_sol.unwrap_or(0.0));
    let dd = if peak > 0.0 && equity_sol.is_some() { ((peak - equity_sol.unwrap()) / peak * 100.0).max(0.0) } else { 0.0 };
    let level = if dd >= halt_pct { "halt" } else if dd >= warn_pct { "warn" } else { "ok" };
    json!({"peakSol": jn(peak), "equitySol": equity_sol.map(jn).unwrap_or(Value::Null),
           "ddPct": jn(js_round(dd, 3)), "level": level, "halted": level == "halt"})
}
pub fn load_breaker(file: &Path) -> Value {
    let r = read_json_state(file);
    match r["status"].as_str() {
        Some("ok") => r["value"].clone(),
        Some("missing") => json!({"peakSol": 0, "equitySol": null, "ddPct": 0, "level": "ok"}),
        _ => json!({"peakSol": 0, "equitySol": null, "ddPct": 100, "level": "halt", "halted": true,
                    "corrupt": true, "haltReason": format!("breaker_state_corrupt:{}", r["error"].as_str().unwrap_or(""))}),
    }
}
/// Dry-run safe: writes only to caller-supplied file/kill paths (tests use temp).
pub fn update_breaker(cfg: &Config, equity_sol: f64, file: &Path, kill_file: &Path, ts_ms: i64) -> Value {
    let prev = load_breaker(file);
    if truthy(prev.get("corrupt")) {
        let mut out = prev.as_object().unwrap().clone();
        out.insert("engagedKill".into(), json!(false));
        return Value::Object(out);
    }
    let mut next = breaker_transition(Some(&prev), Some(equity_sol), cfg.dd_warn_pct, cfg.dd_halt_pct);
    next.as_object_mut().unwrap().insert("updatedAt".into(), json!(iso_utc(ts_ms)));
    let _ = atomic_write_json(file, &next);
    let mut engaged = false;
    if next["level"] == json!("halt") && !kill_file.exists() {
        if let Some(parent) = kill_file.parent() { let _ = fs::create_dir_all(parent); }
        let _ = fs::write(kill_file, format!("auto-engaged by drawdown breaker {}: dd {}% >= halt {}%\n",
            next["updatedAt"].as_str().unwrap_or(""), next["ddPct"], jn(cfg.dd_halt_pct)));
        engaged = true;
    }
    next.as_object_mut().unwrap().insert("engagedKill".into(), json!(engaged));
    next
}
pub fn vol_target_size(base: f64, realized_vol_pct: f64, target_vol_pct: f64, max_trade_sol: f64) -> f64 {
    if !(base > 0.0) { return 0.0; }
    if !(realized_vol_pct > 0.0) || !(target_vol_pct > 0.0) { return base.min(max_trade_sol); }
    js_round((base * (target_vol_pct / realized_vol_pct)).clamp(0.0, max_trade_sol), 6)
}
pub fn realized_vol_pct(closes: &[f64], bars_per_year: f64) -> Option<f64> {
    if closes.len() < 3 { return None; }
    let rets: Vec<f64> = (1..closes.len()).filter(|&i| closes[i] > 0.0 && closes[i - 1] > 0.0)
        .map(|i| (closes[i] / closes[i - 1]).ln()).collect();
    if rets.len() < 2 { return None; }
    Some(js_round(stdev(&rets) * bars_per_year.sqrt() * 100.0, 3))
}
pub fn fresh_session(today: &str) -> Value {
    json!({"date": today, "trades": 0, "wins": 0, "consecutiveLosses": 0, "dailyPnlSol": 0, "halted": false, "haltReason": null})
}
pub fn load_session(file: &Path, today: &str) -> Value {
    let fresh = fresh_session(today);
    let r = read_json_state(file);
    match r["status"].as_str() {
        Some("missing") => fresh,
        Some("corrupt") => { let mut f = fresh; f["halted"] = json!(true);
            f["haltReason"] = json!(format!("session_state_corrupt:{}", r["error"].as_str().unwrap_or("")));
            f["corrupt"] = json!(true); f }
        _ => {
            let s = r["value"].clone();
            if s.get("date").and_then(|v| v.as_str()) != Some(today) { return fresh; }
            let ok = ["trades", "wins", "consecutiveLosses", "dailyPnlSol"].iter()
                .all(|k| s.get(k).map(|v| num_of(Some(v)).is_finite()).unwrap_or(false));
            if !ok { let mut f = fresh; f["halted"] = json!(true);
                f["haltReason"] = json!("session_state_malformed"); f["corrupt"] = json!(true); return f; }
            s
        }
    }
}
pub fn session_guard_check(session: &Value, max_consec: i64, daily_loss_pct: f64, total_capital_sol: f64) -> Value {
    if truthy(session.get("halted")) {
        return json!({"halted": true, "reason": session.get("haltReason").cloned().unwrap_or(json!("session_halted"))});
    }
    let consec = num_of(session.get("consecutiveLosses"));
    if consec >= max_consec as f64 {
        return json!({"halted": true, "reason": format!("consecutive_losses_{}", jn(consec))});
    }
    let pnl = num_of(session.get("dailyPnlSol"));
    let loss_pct = if pnl < 0.0 { (-pnl / total_capital_sol) * 100.0 } else { 0.0 };
    if loss_pct >= daily_loss_pct {
        return json!({"halted": true, "reason": format!("daily_loss_{:.1}pct", loss_pct)});
    }
    json!({"halted": false, "reason": null, "dailyLossPctUsed": jn(js_round(loss_pct, 3))})
}
pub fn record_session_trade(cfg: &Config, pnl_sol: f64, file: &Path, today: &str) -> Value {
    let mut s = load_session(file, today);
    let trades = num_of(s.get("trades")) + 1.0;
    s["trades"] = jn(trades);
    if pnl_sol > 0.0 { s["wins"] = jn(num_of(s.get("wins")) + 1.0); s["consecutiveLosses"] = json!(0); }
    else if pnl_sol < 0.0 { s["consecutiveLosses"] = jn(num_of(s.get("consecutiveLosses")) + 1.0); }
    s["dailyPnlSol"] = jn(js_round(num_of(s.get("dailyPnlSol")) + pnl_sol, 6));
    let chk = session_guard_check(&s, cfg.session_max_consec_losses, cfg.session_daily_loss_pct, cfg.total_capital_sol);
    if chk["halted"] == json!(true) { s["halted"] = json!(true); s["haltReason"] = chk["reason"].clone(); }
    let _ = atomic_write_json(file, &s);
    json!({"session": s, "guard": session_guard_check(&s, cfg.session_max_consec_losses, cfg.session_daily_loss_pct, cfg.total_capital_sol)})
}

// ---------- execution.js ----------
pub fn quote_freshness(fetched_at_ms: i64, now: i64, max_age_ms: i64) -> Value {
    let age = now - fetched_at_ms;
    json!({"fresh": age <= max_age_ms, "ageMs": age})
}
pub fn quote_drift_pct(first_out: f64, requote_out: f64) -> f64 {
    if !(first_out > 0.0) || !(requote_out >= 0.0) { return f64::INFINITY; }
    (requote_out - first_out).abs() / first_out * 100.0
}
pub fn compute_priority_fee_lamports(cu_price_micro: f64, cu_limit: f64, cap_lamports: f64) -> i64 {
    if !(cu_price_micro > 0.0) || !(cu_limit > 0.0) { return 0; }
    let raw = (cu_price_micro * cu_limit / 1e6).ceil() as i64;
    raw.min((cap_lamports.floor() as i64).max(0))
}
pub fn median_fee(fees: &[Value]) -> i64 {
    let mut xs: Vec<f64> = fees.iter().map(|f| num_of(f.get("prioritizationFee"))).filter(|x| x.is_finite()).collect();
    if xs.is_empty() { return 0; }
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let m = xs.len() / 2;
    if xs.len() % 2 == 1 { xs[m] as i64 } else { ((xs[m - 1] + xs[m]) / 2.0).round() as i64 }
}
pub const COMPUTE_BUDGET_PROGRAM_ID: &str = "ComputeBudget111111111111111111111111111111";
/// tx shape: {message:{staticAccountKeys:[..],compiledInstructions:[{programIdIndex,data:[bytes]}]}}
pub fn tx_priority_fee(tx: &Value) -> Value {
    let msg = tx.get("message").unwrap_or(tx);
    let (Some(keys), Some(ixs)) = (msg.get("staticAccountKeys").and_then(|v| v.as_array()),
                                   msg.get("compiledInstructions").and_then(|v| v.as_array()))
        else { return json!({"cuLimit": 0, "cuPriceMicroLamports": 0, "feeLamports": 0}) };
    let (mut cu_limit, mut cu_price) = (0i64, 0i64);
    for ix in ixs {
        let idx = num_of(ix.get("programIdIndex")) as usize;
        if keys.get(idx).and_then(|v| v.as_str()) != Some(COMPUTE_BUDGET_PROGRAM_ID) { continue; }
        let data: Vec<u8> = ix.get("data").and_then(|v| v.as_array())
            .map(|a| a.iter().map(|b| num_of(Some(b)) as u8).collect()).unwrap_or_default();
        if data.len() >= 5 && data[0] == 2 {
            cu_limit = u32::from_le_bytes([data[1], data[2], data[3], data[4]]) as i64;
        } else if data.len() >= 9 && data[0] == 3 {
            cu_price = u64::from_le_bytes(data[1..9].try_into().unwrap()) as i64;
        }
    }
    let fee = if cu_price > 0 && cu_limit > 0 { (cu_price as f64 * cu_limit as f64 / 1e6).ceil() as i64 } else { 0 };
    json!({"cuLimit": cu_limit, "cuPriceMicroLamports": cu_price, "feeLamports": fee})
}
pub fn verify_tx_priority_fee(tx: &Value, cap_lamports: f64) -> Value {
    let mut f = tx_priority_fee(tx);
    let cap = (cap_lamports.floor() as i64).max(0);
    let ok = f["feeLamports"].as_i64().unwrap_or(0) <= cap;
    f["capLamports"] = json!(cap);
    f["ok"] = json!(ok);
    f
}
/// Pure step of confirmWithExpiry: given observed status/blockHeight, decide.
pub fn confirm_step(status: Option<&Value>, block_height: Option<i64>, last_valid: Option<i64>,
                    elapsed_ms: i64, timeout_ms: i64) -> Value {
    if let Some(s) = status {
        if truthy(s.get("err")) {
            return json!({"confirmed": false, "reason": "tx_failed_onchain",
                          "err": serde_json::to_string(&s["err"]).unwrap()});
        }
        let cs = s.get("confirmationStatus").and_then(|v| v.as_str()).unwrap_or("");
        if cs == "confirmed" || cs == "finalized" {
            return json!({"confirmed": true, "status": cs, "slot": or_null(s.get("slot"))});
        }
    }
    if let (Some(bh), Some(lv)) = (block_height, last_valid) {
        if bh > lv { return json!({"confirmed": false, "reason": "blockhash_expired", "blockHeight": bh, "lastValidBlockHeight": lv}); }
    }
    if elapsed_ms >= timeout_ms { return json!({"confirmed": false, "reason": "confirm_timeout"}); }
    json!({"confirmed": false, "reason": "pending"})
}
pub struct IntentStore { pub file: PathBuf }
impl IntentStore {
    pub fn new(file: PathBuf) -> Self { IntentStore { file } }
    fn load(&self) -> Map<String, Value> {
        fs::read_to_string(&self.file).ok()
            .and_then(|r| serde_json::from_str::<Value>(&r).ok())
            .and_then(|v| v.as_object().cloned()).unwrap_or_default()
    }
    fn save(&self, all: &Map<String, Value>) {
        let _ = atomic_write_json(&self.file, &Value::Object(all.clone()));
    }
    fn with_lock<T>(&self, f: impl FnOnce(&Self) -> T) -> Result<T, String> {
        if let Some(parent) = self.file.parent() { let _ = fs::create_dir_all(parent); }
        let lock = PathBuf::from(format!("{}.lock", self.file.to_string_lossy()));
        let start = now_ms();
        loop {
            match fs::OpenOptions::new().write(true).create_new(true).open(&lock) {
                Ok(mut fh) => { let _ = writeln!(fh, "{} {}", std::process::id(), iso_utc(now_ms())); break; }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = fs::metadata(&lock).and_then(|m| m.modified()).ok()
                        .and_then(|t| t.elapsed().ok()).map(|d| d.as_millis() > 10000).unwrap_or(false);
                    if stale { let _ = fs::remove_file(&lock); continue; }
                    if now_ms() - start > 5000 { return Err("intent_store_lock_timeout".into()); }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        let out = f(self);
        let _ = fs::remove_file(&lock);
        Ok(out)
    }
    pub fn create(&self, fields: &Value, ts_ms: i64) -> Result<Value, String> {
        self.with_lock(|s| {
            let mut all = s.load();
            if let Some(id) = fields.get("intentId").and_then(|v| v.as_str()) {
                if let Some(existing) = all.get(id) {
                    return json!({"intent": existing, "duplicate": true});
                }
            }
            let id = fields.get("intentId").and_then(|v| v.as_str()).map(|x| x.to_string())
                .unwrap_or_else(|| format!("intent-{}-{}", ts_ms, std::process::id()));
            let intent = json!({"intentId": id, "status": "created", "ts": ts_ms,
                "side": or_null(fields.get("side")), "inputMint": or_null(fields.get("inputMint")),
                "outputMint": or_null(fields.get("outputMint")),
                "atomicAmount": if truthy(fields.get("atomicAmount")) { json!(match &fields["atomicAmount"] { Value::String(s) => s.clone(), v => v.to_string() }) } else { Value::Null },
                "strategyId": or_null(fields.get("strategyId")),
                "mode": fields.get("mode").cloned().filter(|v| truthy(Some(v))).unwrap_or(json!("live")),
                "positionKey": or_null(fields.get("positionKey"))});
            all.insert(id, intent.clone());
            s.save(&all);
            json!({"intent": intent, "duplicate": false})
        })
    }
    pub fn get(&self, intent_id: &str) -> Value { self.load().get(intent_id).cloned().unwrap_or(Value::Null) }
    pub fn mark(&self, intent_id: &str, status: &str, extra: &Value, ts_ms: i64) -> Result<Value, String> {
        self.with_lock(|s| {
            let mut all = s.load();
            let Some(cur) = all.get(intent_id).cloned() else { return Value::Null };
            let mut m = cur.as_object().cloned().unwrap_or_default();
            m.insert("status".into(), json!(status));
            if let Value::Object(e) = extra { for (k, v) in e { m.insert(k.clone(), v.clone()); } }
            m.insert("updatedTs".into(), json!(ts_ms));
            let out = Value::Object(m);
            all.insert(intent_id.into(), out.clone());
            s.save(&all);
            out
        })
    }
    pub fn active_for(&self, position_key: &str) -> Value {
        let active = ["created", "quoted", "simulated", "submitting", "submitted"];
        self.load().values()
            .find(|i| i.get("positionKey").and_then(|v| v.as_str()) == Some(position_key)
                && active.contains(&i.get("status").and_then(|v| v.as_str()).unwrap_or("")))
            .cloned().unwrap_or(Value::Null)
    }
    pub fn claim_for_submit(&self, intent_id: &str, ts_ms: i64) -> Result<Value, String> {
        self.with_lock(|s| {
            let mut all = s.load();
            let Some(it) = all.get(intent_id).cloned() else {
                return json!({"ok": false, "reason": "intent_not_found"});
            };
            let status = it.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if status != "simulated" {
                return json!({"ok": false, "reason": format!("intent_not_submittable:{}", status)});
            }
            let mut m = it.as_object().cloned().unwrap_or_default();
            m.insert("status".into(), json!("submitting"));
            m.insert("updatedTs".into(), json!(ts_ms));
            let out = Value::Object(m);
            all.insert(intent_id.into(), out.clone());
            s.save(&all);
            json!({"ok": true, "intent": out})
        })
    }
}

// ---------- jupiter.js (normalize + request builders; NO execute/send) ----------
pub fn normalize_quote(raw: Option<&Value>, engine: &str) -> Value {
    let Some(raw) = raw else { return Value::Null };
    let s = |k: &str| match raw.get(k) {
        None | Some(Value::Null) => Value::Null,
        Some(Value::String(x)) => json!(x),
        Some(v) => json!(v.to_string()),
    };
    let n = |k: &str| match raw.get(k) {
        None | Some(Value::Null) => Value::Null,
        Some(v) => jn(num_of(Some(v))),
    };
    json!({"engine": engine, "inAmount": s("inAmount"), "outAmount": s("outAmount"),
        "otherAmountThreshold": s("otherAmountThreshold"), "priceImpactPct": n("priceImpactPct"),
        "contextSlot": or_null(raw.get("contextSlot")), "requestId": or_null(raw.get("requestId")),
        "transaction": if truthy(raw.get("transaction")) { raw["transaction"].clone() } else { or_null(raw.get("swapTransaction")) },
        "lastValidBlockHeight": n("lastValidBlockHeight"), "router": or_null(raw.get("router")),
        "feeBps": n("feeBps"), "raw": raw})
}
pub fn v1_quote_request(cfg: &Config, input_mint: &str, output_mint: &str, atomic_amount: &str) -> Value {
    json!({"method": "GET", "url": format!("{}/swap/v1/quote", cfg.jupiter_base),
        "params": {"inputMint": input_mint, "outputMint": output_mint, "amount": atomic_amount, "slippageBps": cfg.slippage_bps},
        "hasApiKey": !cfg.jup_api_key.is_empty(), "timeoutMs": 20000})
}
pub fn v1_swap_request(cfg: &Config, quote_raw: &Value, user_public_key: &str, priority_fee: Option<f64>) -> Value {
    let mut body = json!({"quoteResponse": quote_raw, "userPublicKey": user_public_key, "wrapAndUnwrapSol": true});
    if let Some(f) = priority_fee {
        if f.is_finite() { body["prioritizationFeeLamports"] = json!((f.floor() as i64).max(0)); }
    }
    json!({"method": "POST", "url": format!("{}/swap/v1/swap", cfg.jupiter_base), "body": body,
        "hasApiKey": !cfg.jup_api_key.is_empty(), "timeoutMs": 20000, "dryRun": true})
}
pub fn v2_order_request(cfg: &Config, input_mint: &str, output_mint: &str, atomic_amount: &str, taker: Option<&str>) -> Result<Value, String> {
    if cfg.jup_api_key.is_empty() { return Err("jupiter_v2_unavailable_no_api_key".into()); }
    let mut params = json!({"inputMint": input_mint, "outputMint": output_mint, "amount": atomic_amount, "slippageBps": cfg.slippage_bps});
    if let Some(t) = taker { params["taker"] = json!(t); }
    Ok(json!({"method": "GET", "url": format!("{}/order", cfg.jupiter_v2_base), "params": params, "timeoutMs": 20000}))
}
/// Dry-run refusal: V2 /execute sends a signed tx — never in this crate.
pub fn execute_v2_dry_run(_signed_tx_b64: &str, _request_id: &str) -> Result<Value, String> {
    Err("dry_run_refusal: executeV2 not ported as a send path (Phase 4 dry-run only)".into())
}

// ---------- rpc.js ----------
pub const PUBLIC_MAINNET: [&str; 2] = ["https://api.mainnet-beta.solana.com", "https://solana-rpc.publicnode.com"];
pub const PUBLIC_DEVNET: [&str; 1] = ["https://api.devnet.solana.com"];
pub fn rpc_candidates(cfg: &Config) -> Vec<String> {
    let mut list = cfg.rpc_urls.clone();
    if !cfg.rpc_url.is_empty() && !list.contains(&cfg.rpc_url) { list.insert(0, cfg.rpc_url.clone()); }
    let defaults: &[&str] = if cfg.network == "devnet" { &PUBLIC_DEVNET } else { &PUBLIC_MAINNET };
    for u in defaults { if !list.contains(&u.to_string()) { list.push(u.to_string()); } }
    list
}
/// Pure pick logic over injected probe results [{url,ok,latencyMs,error}].
pub fn pick_healthy(probes: &[Value]) -> Result<Value, Value> {
    let mut attempts = Vec::new();
    for r in probes {
        attempts.push(json!({"url": r.get("url").cloned().unwrap_or(Value::Null),
            "ok": r.get("ok") == Some(&json!(true)),
            "latencyMs": r.get("latencyMs").cloned().unwrap_or(Value::Null),
            "error": r.get("error").cloned().unwrap_or(Value::Null)}));
        if r.get("ok") == Some(&json!(true)) {
            return Ok(json!({"url": r["url"], "attempts": attempts}));
        }
    }
    Err(json!({"error": "all_rpc_endpoints_down", "attempts": attempts}))
}

// ---------- locks.js (evaluation only; never authorises a send here) ----------
pub fn select_live_strategy(cfg: &Config) -> Value {
    let rg2: Value = fs::read_to_string(cfg.state_dir.join("research_gate_v2.json")).ok()
        .and_then(|r| serde_json::from_str(&r).ok()).unwrap_or(json!({}));
    if let Some(results) = rg2.get("results").and_then(|v| v.as_array()) {
        if let Some(s) = results.iter().find(|r| truthy(r.get("pass"))) {
            return json!({"strategyId": s.get("candidate").cloned().unwrap_or(Value::Null),
                          "source": "v2_gate_survivor", "override": false});
        }
    }
    if !cfg.override_strategy.is_empty() && cfg.override_ack_file.exists() {
        return json!({"strategyId": cfg.override_strategy, "source": "suraj_override", "override": true});
    }
    if !cfg.override_strategy.is_empty() {
        return json!({"strategyId": null, "source": "override_named_but_no_ack_file", "override": false,
            "blockedReason": "OVERRIDE_STRATEGY set but OVERRIDE_ACK file missing — override NOT in effect"});
    }
    json!({"strategyId": null, "source": "none", "override": false,
        "blockedReason": "no strategy has passed all v2 gates and no valid override is in effect"})
}
/// Same lock order/messages as JS assertLiveAllowed, balance injected (no chain read).
pub fn assert_live_allowed(cfg: &Config, env: &HashMap<String, String>, balance_sol: Option<f64>) -> Result<Value, String> {
    if cfg.kill_switch_on() { return Err("KILL switch present — trading halted".into()); }
    if cfg.dry_run { return Err("DRY_RUN=true — refusing to send".into()); }
    if !cfg.live { return Err("LIVE is not true — refusing to send".into()); }
    if !cfg.arm_file.exists() { return Err("ARM_LIVE file absent — live locked (only the operator can authorise creating it)".into()); }
    if !cfg.backtest_gate_pass() { return Err("Backtest gate has NOT passed (state/backtest_gate.json) — live locked, stay dry-run".into()); }
    let sel = select_live_strategy(cfg);
    if sel.get("strategyId").map(|v| v.is_null()).unwrap_or(true) {
        return Err(format!("v2 strategy gate: {} — refusing to send",
            sel.get("blockedReason").and_then(|v| v.as_str()).unwrap_or("no strategy selected")));
    }
    let today = iso_utc(now_ms())[..10].to_string();
    let sess = load_session(&cfg.session_file, &today);
    let guard = session_guard_check(&sess, cfg.session_max_consec_losses, cfg.session_daily_loss_pct, cfg.total_capital_sol);
    if guard["halted"] == json!(true) {
        return Err(format!("session P&L guard halted: {} — refusing to send", guard["reason"].as_str().unwrap_or("")));
    }
    let br = load_breaker(&cfg.breaker_file);
    if truthy(br.get("corrupt")) { return Err("drawdown breaker state is CORRUPT — loaded as halted, refusing to send until inspected".into()); }
    if br.get("level").and_then(|v| v.as_str()) == Some("halt") || truthy(br.get("halted")) {
        return Err(format!("drawdown breaker halted (dd {}%) — refusing to send", br["ddPct"]));
    }
    if cfg.network == "mainnet-beta" {
        for k in ["TOTAL_CAPITAL_SOL", "MAX_TRADE_SOL", "MAX_DAILY_LOSS_SOL", "MAX_TOTAL_LOSS_SOL"] {
            if env.get(k).map(|v| v.is_empty()).unwrap_or(true) {
                return Err(format!("{} must be set explicitly in .env for live mainnet", k));
            }
        }
    }
    let required = cfg.max_trade_sol + cfg.fee_reserve_sol;
    match balance_sol {
        None => Err("funded balance unknown — refusing to send (fail closed)".into()),
        Some(b) if !b.is_finite() => Err("funded balance unknown — refusing to send (fail closed)".into()),
        Some(b) if b < required => Err(format!("funded balance {} SOL below required {:.4} SOL (max trade + fee reserve) — refusing to send", jn(b), required)),
        Some(b) => Ok(json!({"strategy": sel, "balanceSol": jn(b)})),
    }
}
const SHA_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{word:08x}"));
    }
    out
}
