//! Port of `solana_trading_factory_8b/v14_work/build_v14_slices.py`.
//!
//! Solana Trading God v14 latest-data slices (data only, paper-only).
//! Train: Aug-Sep 2026 only. Oct-Nov opened ONLY for holdout_probe (scoring).
//! Past-only features; forward 60m Binance spot label-only in completion.
//! LONG only if trending up AND fwd60 > 0.63% (0.53% cost+0.10% slippage),
//! else FLAT (FLAT sample drawn from fwd MFE<=hurdle / downtrend).
//!
//! External tools (subprocess): `unzip -p` for zip CSVs, `tar -xzOf` for
//! streaming OKX L2 tar.gz members. Output is shadow-only: `--out-dir` is
//! required and the live `v14_work/slices` directory is refused.

use crate::pycompat::{py_dumps_indent1, py_dumps_no_ascii, sha256_hex, PyRandom};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

const HURDLE: f64 = 0.0063;
const NAN: f64 = f64::NAN;
const AUG1_S: i64 = 1785542400; // 2026-08-01 UTC
const OCT1_S: i64 = 1790812800; // 2026-10-01 UTC

// ---------------------------------------------------------------------------
// Row: one spot minute plus every merged/derived column the script uses.
// Missing merged values are NaN, mirroring pandas left-join / merge_asof.
// ---------------------------------------------------------------------------

struct Row {
    minute: i64,
    open_time_us: i64,
    high: f64,
    low: f64,
    close: f64,
    return_15m: f64,
    return_60m: f64,
    return_240m: f64,
    return_1440m: f64,
    realized_vol_60m: f64,
    atr_14m_pct: f64,
    ema_spread: f64,
    rsi_14: f64,
    bb_width_20: f64,
    fwd60: f64,
    fwd_mfe60: f64,
    is_long: bool,
    is_flat: bool,
    // perp
    perp_close: f64,
    perp_vol: f64,
    perp_count: f64,
    perp_tbv: f64,
    mark_close: f64,
    basis_bps: f64,
    mark_dev_bps: f64,
    perp_taker_share: f64,
    perp_vol_z60: f64,
    perp_ret60: f64,
    basis_chg60_bps: f64,
    fund_last: f64,
    fund_z: f64,
    // kraken
    k_vol: f64,
    k_buy: f64,
    k_sell: f64,
    k_mkt: f64,
    k_count: f64,
    k_close: f64,
    k_vol_60: f64,
    k_buy_60: f64,
    k_sell_60: f64,
    k_mkt_60: f64,
    k_count_60: f64,
    k_imb60: f64,
    k_imb1: f64,
    k_mkt_share60: f64,
    k_dev_bps: f64,
    k_vol_z60: f64,
    // okx funding
    okx_fund: f64,
    okx_fund_z30: f64,
    okx_fund_chg3: f64,
    okx_fund_streak: f64,
}

impl Row {
    fn new(minute: i64, open_time_us: i64, high: f64, low: f64, close: f64) -> Self {
        Row {
            minute,
            open_time_us,
            high,
            low,
            close,
            return_15m: NAN,
            return_60m: NAN,
            return_240m: NAN,
            return_1440m: NAN,
            realized_vol_60m: NAN,
            atr_14m_pct: NAN,
            ema_spread: NAN,
            rsi_14: NAN,
            bb_width_20: NAN,
            fwd60: NAN,
            fwd_mfe60: NAN,
            is_long: false,
            is_flat: false,
            perp_close: NAN,
            perp_vol: NAN,
            perp_count: NAN,
            perp_tbv: NAN,
            mark_close: NAN,
            basis_bps: NAN,
            mark_dev_bps: NAN,
            perp_taker_share: NAN,
            perp_vol_z60: NAN,
            perp_ret60: NAN,
            basis_chg60_bps: NAN,
            fund_last: NAN,
            fund_z: NAN,
            k_vol: NAN,
            k_buy: NAN,
            k_sell: NAN,
            k_mkt: NAN,
            k_count: NAN,
            k_close: NAN,
            k_vol_60: NAN,
            k_buy_60: NAN,
            k_sell_60: NAN,
            k_mkt_60: NAN,
            k_count_60: NAN,
            k_imb60: NAN,
            k_imb1: NAN,
            k_mkt_share60: NAN,
            k_dev_bps: NAN,
            k_vol_z60: NAN,
            okx_fund: NAN,
            okx_fund_z30: NAN,
            okx_fund_chg3: NAN,
            okx_fund_streak: NAN,
        }
    }
}

// ---------------------------------------------------------------------------
// Small helpers: subprocess CSV extraction, parsing, dates, formatting.
// ---------------------------------------------------------------------------

fn unzip_p(path: &Path) -> Result<Vec<u8>, String> {
    let out = Command::new("unzip")
        .arg("-p")
        .arg(path)
        .output()
        .map_err(|e| format!("unzip -p {}: {e}", path.display()))?;
    if !out.status.success() {
        return Err(format!(
            "unzip -p {} failed: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

fn parse_f64(s: &str) -> f64 {
    let s = s.trim();
    if s.is_empty() {
        NAN
    } else {
        s.parse::<f64>().unwrap_or(NAN)
    }
}

fn parse_i64(s: &str) -> i64 {
    let s = s.trim();
    s.parse::<i64>()
        .unwrap_or_else(|_| s.parse::<f64>().map(|v| v as i64).unwrap_or(0))
}

/// Split CSV bytes into lines (no quoted fields in any of these files).
fn csv_lines(data: &[u8]) -> Vec<&str> {
    let text = std::str::from_utf8(data).unwrap_or("");
    text.lines().filter(|l| !l.is_empty()).collect()
}

fn header_index(header: &str, name: &str) -> Result<usize, String> {
    header
        .split(',')
        .position(|h| h.trim() == name)
        .ok_or_else(|| format!("column {name} not in header {header}"))
}

fn field<'a>(line: &'a str, idx: usize) -> &'a str {
    line.split(',').nth(idx).unwrap_or("")
}

/// Days since epoch -> (year, month, day), Howard Hinnant's algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe as i64 - 719468
}

fn fmt_ts_minute(epoch_s: i64) -> String {
    // "%Y-%m-%d %H:%M UTC"
    let days = epoch_s.div_euclid(86400);
    let secs = epoch_s.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        secs / 3600,
        (secs % 3600) / 60
    )
}

fn fmt_ts_iso(epoch_s: i64) -> String {
    // "%Y-%m-%dT%H:%M:%SZ"
    let days = epoch_s.div_euclid(86400);
    let secs = epoch_s.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

fn fmt_ts_pandas(open_time_us: i64) -> String {
    // str(pd.Timestamp): "2026-08-01 00:00:00+00:00"
    let epoch_s = open_time_us.div_euclid(1_000_000);
    let us = open_time_us.rem_euclid(1_000_000);
    let days = epoch_s.div_euclid(86400);
    let secs = epoch_s.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    let base = format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    );
    if us == 0 {
        format!("{base}+00:00")
    } else {
        format!("{base}.{us:06}+00:00")
    }
}

/// Python f-string fixed-point: f"{x:+.3f}" / f"{x:.4f}".
/// Rust's float formatting is exact with round-half-even, like CPython;
/// only nan/inf spellings differ, handled here.
fn fmt_f(x: f64, d: usize, signed: bool) -> String {
    if x.is_nan() {
        return if signed { "+nan".into() } else { "nan".into() };
    }
    if x.is_infinite() {
        return if x > 0.0 {
            if signed { "+inf".into() } else { "inf".into() }
        } else {
            "-inf".into()
        };
    }
    if signed {
        format!("{x:+.*}", d)
    } else {
        format!("{x:.*}", d)
    }
}

fn pct(x: f64, d: usize) -> String {
    format!("{}%", fmt_f(x * 100.0, d, true))
}

fn num(x: f64, d: usize) -> String {
    fmt_f(x, d, false)
}

// ---------------------------------------------------------------------------
// pandas-equivalent rolling / ewm primitives.
// rolling(w) has min_periods=w: a window containing NaN has fewer than w
// non-NaN observations, so the result is NaN. std is ddof=1.
// ---------------------------------------------------------------------------

fn rolling_mean_std(x: &[f64], w: usize, min_periods: usize) -> (Vec<f64>, Vec<f64>) {
    let n = x.len();
    let mut means = vec![NAN; n];
    let mut stds = vec![NAN; n];
    for i in 0..n {
        let start = (i + 1).saturating_sub(w);
        let win = &x[start..=i];
        let mut count = 0usize;
        let mut sum = 0.0f64;
        for &v in win {
            if !v.is_nan() {
                count += 1;
                sum += v;
            }
        }
        if count < min_periods || count == 0 {
            continue;
        }
        let mean = sum / count as f64;
        means[i] = mean;
        if count >= 2 {
            let mut ss = 0.0f64;
            for &v in win {
                if !v.is_nan() {
                    let d = v - mean;
                    ss += d * d;
                }
            }
            stds[i] = (ss / (count - 1) as f64).sqrt();
        }
    }
    (means, stds)
}

fn rolling_mean(x: &[f64], w: usize) -> Vec<f64> {
    rolling_mean_std(x, w, w).0
}

fn rolling_std(x: &[f64], w: usize) -> Vec<f64> {
    rolling_mean_std(x, w, w).1
}

fn rolling_sum(x: &[f64], w: usize) -> Vec<f64> {
    let n = x.len();
    let mut out = vec![NAN; n];
    for i in 0..n {
        if i + 1 < w {
            continue;
        }
        let win = &x[i + 1 - w..=i];
        let mut count = 0usize;
        let mut sum = 0.0f64;
        for &v in win {
            if !v.is_nan() {
                count += 1;
                sum += v;
            }
        }
        if count >= w {
            out[i] = sum;
        }
    }
    out
}

/// ewm(alpha, adjust=False).mean(): seeded at the first non-NaN value
/// (pandas ignores leading NaNs), then y = (1-alpha)*y + alpha*x.
fn ewm_alpha(x: &[f64], alpha: f64) -> Vec<f64> {
    let mut out = vec![NAN; x.len()];
    let mut y = NAN;
    for i in 0..x.len() {
        if x[i].is_nan() {
            if !y.is_nan() {
                out[i] = y;
            }
            continue;
        }
        y = if y.is_nan() {
            x[i]
        } else {
            (1.0 - alpha) * y + alpha * x[i]
        };
        out[i] = y;
    }
    out
}

fn shift(x: &[f64], n: isize) -> Vec<f64> {
    let len = x.len() as isize;
    (0..len)
        .map(|i| {
            let j = i - n;
            if j >= 0 && j < len {
                x[j as usize]
            } else {
                NAN
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Spot loading + add_base
// ---------------------------------------------------------------------------

fn load_spot(spot_dir: &Path, months: &[&str]) -> Result<Vec<Row>, String> {
    let mut rows = Vec::new();
    for m in months {
        let path = spot_dir.join(format!("SOLUSDT-1m-2026-{m}.zip"));
        let data = unzip_p(&path)?;
        // headerless: open_time,open,high,low,close,volume,close_time,
        // quote_volume,trades,tbb,tbq,ignore ; open_time in microseconds
        for line in csv_lines(&data) {
            let open_time = parse_i64(field(line, 0));
            let high = parse_f64(field(line, 2));
            let low = parse_f64(field(line, 3));
            let close = parse_f64(field(line, 4));
            let minute = open_time.div_euclid(60_000_000);
            rows.push(Row::new(minute, open_time, high, low, close));
        }
    }
    Ok(rows)
}

fn add_base(rows: &mut [Row]) {
    let n = rows.len();
    let close: Vec<f64> = rows.iter().map(|r| r.close).collect();
    let high: Vec<f64> = rows.iter().map(|r| r.high).collect();
    let low: Vec<f64> = rows.iter().map(|r| r.low).collect();

    let logret: Vec<f64> = (0..n)
        .map(|i| {
            if i == 0 {
                NAN
            } else {
                (close[i] / close[i - 1]).ln()
            }
        })
        .collect();
    let realized_vol = rolling_std(&logret, 60);

    let ret = |k: usize| -> Vec<f64> {
        (0..n)
            .map(|i| {
                if i >= k {
                    close[i] / close[i - k] - 1.0
                } else {
                    NAN
                }
            })
            .collect()
    };
    let ret15 = ret(15);
    let ret60 = ret(60);
    let ret240 = ret(240);
    let ret1440 = ret(1440);

    // TR = max(high-low, |high-prev_close|, |low-prev_close|), skipna
    let tr: Vec<f64> = (0..n)
        .map(|i| {
            let mut m = high[i] - low[i];
            if i > 0 {
                m = m.max((high[i] - close[i - 1]).abs());
                m = m.max((low[i] - close[i - 1]).abs());
            }
            m
        })
        .collect();
    let atr_mean = rolling_mean(&tr, 14);

    let ema12 = ewm_alpha(&close, 2.0 / (12.0 + 1.0));
    let ema26 = ewm_alpha(&close, 2.0 / (26.0 + 1.0));

    // delta = close.diff(); gain/loss ewm alpha=1/14 seeded at first
    // non-NaN diff (index 1); loss 0 replaced by NaN.
    let mut gain_in = vec![NAN; n];
    let mut loss_in = vec![NAN; n];
    for i in 1..n {
        let delta = close[i] - close[i - 1];
        // gain = delta.clip(lower=0); loss = (-delta.clip(upper=0))
        gain_in[i] = if delta.is_nan() { NAN } else { delta.max(0.0) };
        loss_in[i] = if delta.is_nan() {
            NAN
        } else if delta < 0.0 {
            -delta
        } else {
            0.0
        };
    }
    let gain = ewm_alpha(&gain_in, 1.0 / 14.0);
    let loss = ewm_alpha(&loss_in, 1.0 / 14.0);

    let sma20 = rolling_mean(&close, 20);
    let std20 = rolling_std(&close, 20);

    for i in 0..n {
        let r = &mut rows[i];
        r.return_15m = ret15[i];
        r.return_60m = ret60[i];
        r.return_240m = ret240[i];
        r.return_1440m = ret1440[i];
        r.realized_vol_60m = realized_vol[i];
        r.atr_14m_pct = atr_mean[i] / close[i];
        r.ema_spread = (ema12[i] - ema26[i]) / close[i];
        let loss_i = if loss[i] == 0.0 { NAN } else { loss[i] };
        r.rsi_14 = 100.0 - 100.0 / (1.0 + gain[i] / loss_i);
        r.bb_width_20 = (4.0 * std20[i]) / sma20[i];
        r.fwd60 = if i + 60 < n {
            close[i + 60] / close[i] - 1.0
        } else {
            NAN
        };
        // mfe[i] = max(high[i+1..i+61]) / close[i] - 1 for i < n-60
        r.fwd_mfe60 = if i + 60 < n {
            let mut mx = f64::NEG_INFINITY;
            for &h in &high[i + 1..i + 61] {
                if h > mx {
                    mx = h;
                }
            }
            mx / close[i] - 1.0
        } else {
            NAN
        };
        let trend_up = r.return_60m > 0.002
            && r.return_240m > 0.005
            && r.ema_spread > 0.0005
            && r.rsi_14 >= 55.0
            && r.rsi_14 <= 72.0;
        // down = return_60m<-0.002 & return_240m<-0.005 & ema_spread<-0.0005
        // (computed in the script but not used for selection)
        r.is_long = trend_up && r.fwd60 > HURDLE;
        r.is_flat = !r.is_long && r.fwd_mfe60 <= HURDLE;
    }
}

// ---------------------------------------------------------------------------
// Selection / rendering
// ---------------------------------------------------------------------------

/// pick(): shuffle indices with PyRandom(seed), greedily take those at
/// least `gap` away from every already-taken index, return sorted.
/// Neighbour-only check on the sorted taken set is equivalent.
fn pick(idxs: &[usize], n: usize, gap: usize, seed: u64) -> Vec<usize> {
    let mut idx: Vec<usize> = idxs.to_vec();
    PyRandom::new(seed).shuffle(&mut idx);
    let mut out: Vec<usize> = Vec::new(); // kept sorted
    for i in idx {
        let pos = out.partition_point(|&u| u < i);
        let ok_left = pos == 0 || i - out[pos - 1] >= gap;
        let ok_right = pos == out.len() || out[pos] - i >= gap;
        if !ok_left || !ok_right {
            continue;
        }
        out.insert(pos, i);
        if out.len() >= n {
            break;
        }
    }
    out
}

fn base_prompt(r: &Row, context: &str) -> String {
    let ts = fmt_ts_minute(r.open_time_us.div_euclid(1_000_000));
    format!(
        "Instruction: Paper-only SOL spot decision, long/flat only, no leverage or shorting. \
         Using only the past snapshot, choose LONG or FLAT. Derivatives/flow context is monitor-only context for the spot decision.\n\
         Snapshot {ts}: spot close {} USDT. Past spot returns 15m {}, 60m {}, 240m {}, 1440m {}. \
         Realised volatility 60m {}; ATR14 {}; Bollinger width {}; RSI14 {}; EMA12-26 spread {}. \
         {context}",
        num(r.close, 4),
        pct(r.return_15m, 3),
        pct(r.return_60m, 3),
        pct(r.return_240m, 3),
        pct(r.return_1440m, 3),
        pct(r.realized_vol_60m, 3),
        pct(r.atr_14m_pct, 3),
        pct(r.bb_width_20, 3),
        num(r.rsi_14, 1),
        pct(r.ema_spread, 3),
    )
}

fn response(r: &Row, kind: &str, context_note: &str) -> String {
    let label = format!(
        "Historical label (not knowable at decision time): forward 60m spot return {}, \
         max favourable excursion {}.",
        pct(r.fwd60, 3),
        pct(r.fwd_mfe60, 3)
    );
    if kind == "LONG" {
        format!(
            "Response: LONG. Past-only spot regime is trending up (positive 60m/240m returns, positive EMA spread, RSI in a healthy uptrend zone) \
             and {context_note}. The move can plausibly clear the ~0.63% round-trip hurdle (0.53% costs + 0.10% slippage buffer). {label} \
             The forward outcome beat the hurdle, consistent with taking the trend in paper. Spot only, no leverage. Paper-only historical example, not a live signal."
        )
    } else {
        format!(
            "Response: FLAT. Past-only spot regime shows no qualifying uptrend edge (range-bound, downtrend, or weak trend) and {context_note}. \
             A long entry must clear ~0.63% round-trip costs plus slippage (0.53% + 0.10% buffer). {label} \
             Even the best favourable excursion in the next 60 minutes did not beat the 0.63% hurdle, so staying FLAT avoided a cost-losing entry. \
             Wait for trend/volatility expansion. Paper-only historical example, not a live signal."
        )
    }
}

fn stats_value(
    name: &str,
    rows: usize,
    long: usize,
    flat: usize,
    bytes: usize,
    sha: &str,
    cand: Option<(usize, usize)>,
) -> Value {
    let mut m = Map::new();
    m.insert("name".into(), Value::String(name.into()));
    m.insert("rows".into(), Value::from(rows));
    m.insert("long".into(), Value::from(long));
    m.insert("flat".into(), Value::from(flat));
    m.insert("bytes".into(), Value::from(bytes));
    m.insert("sha256".into(), Value::String(sha.into()));
    if let Some((cl, cf)) = cand {
        m.insert("cand_long".into(), Value::from(cl));
        m.insert("cand_flat".into(), Value::from(cf));
    }
    Value::Object(m)
}

fn print_stats(st: &Value) {
    // Python dict repr, insertion order
    let obj = st.as_object().unwrap();
    let parts: Vec<String> = obj
        .iter()
        .map(|(k, v)| match v {
            Value::String(s) => format!("'{k}': '{s}'"),
            _ => format!("'{k}': {v}"),
        })
        .collect();
    println!("{{{}}}", parts.join(", "));
}

#[allow(clippy::too_many_arguments)]
fn build<F, G>(
    spot: &[Row],
    seen: &mut HashSet<String>,
    out_dir: &Path,
    name: &str,
    context_fn: F,
    note_fn: G,
    cand_idx: &[usize],
    n_long: usize,
    n_flat: usize,
    gap: usize,
    seed: u64,
) -> Result<Value, String>
where
    F: Fn(&Row, usize) -> Option<String>,
    G: Fn(&Row, usize) -> &'static str,
{
    let valid: Vec<usize> = cand_idx
        .iter()
        .copied()
        .filter(|&i| context_fn(&spot[i], i).is_some())
        .collect();
    let longs: Vec<usize> = valid.iter().copied().filter(|&i| spot[i].is_long).collect();
    let flats: Vec<usize> = valid.iter().copied().filter(|&i| spot[i].is_flat).collect();
    let sel_long = pick(&longs, n_long, 5, seed);
    let mut sel_flat = pick(&flats, n_flat, gap, seed + 1);
    let total = n_long + n_flat;
    if sel_long.len() + sel_flat.len() < total {
        let in_flat: HashSet<usize> = sel_flat.iter().copied().collect();
        let rest: Vec<usize> = flats.iter().copied().filter(|i| !in_flat.contains(i)).collect();
        let extra = pick(&rest, total - sel_long.len() - sel_flat.len(), 5, seed + 2);
        sel_flat.extend(extra);
        sel_flat.sort_unstable();
    }
    let mut rows: Vec<String> = Vec::new();
    let mut kinds: Vec<&str> = Vec::new();
    for (kind, idxs) in [("LONG", &sel_long), ("FLAT", &sel_flat)] {
        for &i in idxs {
            let r = &spot[i];
            let ctx = match context_fn(r, i) {
                Some(c) => c,
                None => continue,
            };
            let prompt = base_prompt(r, &ctx);
            let text = format!("{prompt}\n{}", response(r, kind, note_fn(r, i)));
            if text.contains("target_") || prompt.to_lowercase().contains("forward") {
                return Err(format!("assert failed: leakage in {name} {i}"));
            }
            if !(AUG1_S * 1_000_000 <= r.open_time_us && r.open_time_us < OCT1_S * 1_000_000) {
                return Err(format!("assert failed: ts out of Aug-Sep in {name} {i}"));
            }
            let h = sha256_hex(text.as_bytes());
            if seen.contains(&h) {
                return Err(format!("dup {name} {i}"));
            }
            seen.insert(h);
            rows.push(text);
            kinds.push(kind);
        }
    }
    let mut order: Vec<usize> = (0..rows.len()).collect();
    PyRandom::new(seed + 3).shuffle(&mut order);
    let rows: Vec<String> = order.iter().map(|&j| rows[j].clone()).collect();
    let kinds: Vec<&str> = order.iter().map(|&j| kinds[j]).collect();

    let mut data = String::new();
    for t in &rows {
        let mut m = Map::new();
        m.insert("text".into(), Value::String(t.clone()));
        data.push_str(&py_dumps_no_ascii(&Value::Object(m)));
        data.push('\n');
    }
    let path = out_dir.join(format!("{name}.jsonl"));
    std::fs::write(&path, &data).map_err(|e| format!("write {}: {e}", path.display()))?;
    let st = stats_value(
        name,
        rows.len(),
        kinds.iter().filter(|&&k| k == "LONG").count(),
        kinds.iter().filter(|&&k| k == "FLAT").count(),
        data.len(),
        &sha256_hex(data.as_bytes()),
        Some((longs.len(), flats.len())),
    );
    print_stats(&st);
    Ok(st)
}

// ---------------------------------------------------------------------------
// OKX L2
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct L2Feat {
    spread_bps: f64,
    imb5: f64,
    imb20: f64,
    imb100: f64,
    depth_ratio20: f64,
    micro_dev_bps: f64,
    mid: f64,
    imb20_chg60: f64,
}

fn find_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Parse the first 100 [price, size, ...] levels of `"asks":[...]` /
/// `"bids":[...]` in one L2 JSON line. Values may be quoted or bare.
fn parse_levels(line: &[u8], key: &[u8]) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    let start = match find_subslice(line, key) {
        Some(p) => p + key.len(),
        None => return out,
    };
    let mut i = start;
    while i < line.len() && out.len() < 100 {
        match line[i] {
            b']' => break, // end of outer array
            b'[' => {
                i += 1;
                let mut vals: Vec<f64> = Vec::new();
                while i < line.len() && line[i] != b']' {
                    match line[i] {
                        b'"' => {
                            let s = i + 1;
                            let mut e = s;
                            while e < line.len() && line[e] != b'"' {
                                e += 1;
                            }
                            vals.push(parse_f64(std::str::from_utf8(&line[s..e]).unwrap_or("")));
                            i = e + 1;
                        }
                        b',' | b' ' => i += 1,
                        _ => {
                            let s = i;
                            while i < line.len() && line[i] != b',' && line[i] != b']' {
                                i += 1;
                            }
                            vals.push(parse_f64(
                                std::str::from_utf8(&line[s..i]).unwrap_or("").trim(),
                            ));
                        }
                    }
                }
                i += 1; // skip ']'
                if vals.len() >= 2 {
                    out.push((vals[0], vals[1]));
                }
            }
            _ => i += 1,
        }
    }
    out
}

fn l2_features(
    okx_dir: &Path,
    day: &str,
    base_minute: i64,
) -> Result<HashMap<i64, L2Feat>, String> {
    let targets: HashSet<i64> = (0..1440).step_by(2).map(|k| base_minute + k).collect();
    let path = okx_dir
        .join("l2_5000lv")
        .join(format!("SOL-USDT-SWAP-L2orderbook-5000lv-{day}.tar.gz"));
    let mut child = Command::new("tar")
        .arg("-xzOf")
        .arg(&path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("tar -xzOf {}: {e}", path.display()))?;
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::with_capacity(1 << 20, stdout);
    let mut feats: HashMap<i64, L2Feat> = HashMap::new();
    let mut line: Vec<u8> = Vec::with_capacity(1 << 17);
    let mut complete = false;
    loop {
        line.clear();
        let n = reader
            .read_until(b'\n', &mut line)
            .map_err(|e| format!("read l2 {day}: {e}"))?;
        if n == 0 {
            break;
        }
        // ts field near start: ..."ts":"<ms>"...
        let head = &line[..line.len().min(256)];
        let pos = match find_subslice(head, b"\"ts\":\"") {
            Some(p) => Some(p),
            None => find_subslice(&line, b"\"ts\":\""),
        };
        let i = match pos {
            Some(p) => p,
            None => continue,
        };
        if i + 19 > line.len() {
            continue;
        }
        let ts_ms: i64 = match std::str::from_utf8(&line[i + 6..i + 19])
            .unwrap_or("")
            .parse()
        {
            Ok(v) => v,
            Err(_) => continue,
        };
        let minute = ts_ms.div_euclid(60000);
        if !targets.contains(&minute) || feats.contains_key(&minute) {
            continue;
        }
        let asks = parse_levels(&line, b"\"asks\":[");
        let bids = parse_levels(&line, b"\"bids\":[");
        if asks.is_empty() || bids.is_empty() {
            continue;
        }
        let (ba, bb) = (asks[0].0, bids[0].0);
        let mid = (ba + bb) / 2.0;
        let imb = |n: usize| -> (f64, f64, f64) {
            let bd: f64 = bids.iter().take(n).map(|b| b.1).sum();
            let ad: f64 = asks.iter().take(n).map(|a| a.1).sum();
            let v = if bd + ad > 0.0 {
                (bd - ad) / (bd + ad)
            } else {
                NAN
            };
            (v, bd, ad)
        };
        let (i5, _, _) = imb(5);
        let (i20, bd20, ad20) = imb(20);
        let (i100, _, _) = imb(100);
        let micro = (ba * bids[0].1 + bb * asks[0].1) / (bids[0].1 + asks[0].1);
        feats.insert(
            minute,
            L2Feat {
                spread_bps: (ba - bb) / mid * 1e4,
                imb5: i5,
                imb20: i20,
                imb100: i100,
                depth_ratio20: if ad20 != 0.0 { bd20 / ad20 } else { NAN },
                micro_dev_bps: (micro - mid) / mid * 1e4,
                mid,
                imb20_chg60: NAN,
            },
        );
        if feats.len() == targets.len() {
            complete = true;
            break;
        }
    }
    drop(reader);
    if complete {
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|e| format!("tar wait {}: {e}", path.display()))?;
    if !complete && !status.success() {
        let mut err = String::new();
        if let Some(mut se) = child.stderr.take() {
            let _ = se.read_to_string(&mut err);
        }
        return Err(format!(
            "tar -xzOf {} failed: {}",
            path.display(),
            err.trim()
        ));
    }
    println!("l2 {day} {}", feats.len());
    Ok(feats)
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

fn normalize_path(p: &Path) -> PathBuf {
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(p)
    };
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn run(args: &[String]) -> Result<i32, String> {
    let mut root = PathBuf::from("/home/hatch/workspace");
    let mut out_dir: Option<PathBuf> = None;
    let mut stats_out: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let (flag, inline_val) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (a.clone(), None),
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
        match flag.as_str() {
            "--root" => root = PathBuf::from(take_val(&mut i)?),
            "--out-dir" => out_dir = Some(PathBuf::from(take_val(&mut i)?)),
            "--stats-out" => stats_out = Some(PathBuf::from(take_val(&mut i)?)),
            other => return Err(format!("unknown argument: {other}")),
        }
        i += 1;
    }
    let out_dir = out_dir.ok_or("--out-dir is required (shadow output directory)")?;
    // Shadow-only: refuse the live slices directory (or anything inside it).
    let live = normalize_path(
        &root
            .join("solana_trading_factory_8b")
            .join("v14_work")
            .join("slices"),
    );
    let out_norm = normalize_path(&out_dir);
    let out_canon = std::fs::canonicalize(&out_dir).unwrap_or_else(|_| out_norm.clone());
    let live_canon = std::fs::canonicalize(&live).unwrap_or_else(|_| live.clone());
    if out_norm == live
        || out_norm.starts_with(&live)
        || out_canon == live_canon
        || out_canon.starts_with(&live_canon)
    {
        return Err(format!(
            "refusing to write live slices directory: {}",
            out_dir.display()
        ));
    }
    std::fs::create_dir_all(&out_dir)
        .map_err(|e| format!("create {}: {e}", out_dir.display()))?;

    let spot_dir = root.join("solana_dataset_lane/data/binance_solusdt_1m_2026");
    let perp_dir = root.join("solana_dataset_lane/data/binance_solusdt_perp_2026");
    let krak_dir = root.join("solana_dataset_lane/data/kraken_2026q3/sol_extract");
    let okx_dir = root.join("solana_dataset_lane/data/okx_historical");

    // ---------- spot train ----------
    let mut spot = load_spot(&spot_dir, &["08", "09"])?;
    add_base(&mut spot);
    let ts_min = spot.iter().map(|r| r.open_time_us).min().unwrap_or(0);
    let ts_max = spot.iter().map(|r| r.open_time_us).max().unwrap_or(0);
    println!(
        "spot train {} {} {} long cand {} flat cand {}",
        spot.len(),
        fmt_ts_pandas(ts_min),
        fmt_ts_pandas(ts_max),
        spot.iter().filter(|r| r.is_long).count(),
        spot.iter().filter(|r| r.is_flat).count()
    );
    if ts_max >= OCT1_S * 1_000_000 {
        return Err("assert failed: spot train ts.max() >= 2026-10-01".into());
    }
    let elig: Vec<usize> = (1440..spot.len().saturating_sub(61)).collect();

    // ---------- perp ----------
    {
        let mut perp_map: HashMap<i64, (f64, f64, f64, f64)> = HashMap::new();
        for m in ["08", "09"] {
            let path = perp_dir
                .join("klines")
                .join(format!("SOLUSDT-1m-2026-{m}.zip"));
            let data = unzip_p(&path)?;
            let lines = csv_lines(&data);
            let header = lines.first().copied().unwrap_or("");
            let (iot, ic, iv, icnt, itbv) = (
                header_index(header, "open_time")?,
                header_index(header, "close")?,
                header_index(header, "volume")?,
                header_index(header, "count")?,
                header_index(header, "taker_buy_volume")?,
            );
            for line in &lines[1..] {
                let minute = parse_i64(field(line, iot)).div_euclid(60000);
                perp_map.insert(
                    minute,
                    (
                        parse_f64(field(line, ic)),
                        parse_f64(field(line, iv)),
                        parse_f64(field(line, icnt)),
                        parse_f64(field(line, itbv)),
                    ),
                );
            }
        }
        let mut mark_map: HashMap<i64, f64> = HashMap::new();
        for m in ["08", "09"] {
            let path = perp_dir
                .join("markPriceKlines")
                .join(format!("SOLUSDT-1m-2026-{m}.zip"));
            let data = unzip_p(&path)?;
            let lines = csv_lines(&data);
            let header = lines.first().copied().unwrap_or("");
            let iot = header_index(header, "open_time")?;
            let ic = header_index(header, "close")?;
            for line in &lines[1..] {
                let minute = parse_i64(field(line, iot)).div_euclid(60000);
                mark_map.insert(minute, parse_f64(field(line, ic)));
            }
        }
        for r in spot.iter_mut() {
            if let Some(&(c, v, cnt, tbv)) = perp_map.get(&r.minute) {
                r.perp_close = c;
                r.perp_vol = v;
                r.perp_count = cnt;
                r.perp_tbv = tbv;
            }
            if let Some(&mc) = mark_map.get(&r.minute) {
                r.mark_close = mc;
            }
            r.basis_bps = (r.perp_close / r.close - 1.0) * 1e4;
            r.mark_dev_bps = (r.mark_close / r.perp_close - 1.0) * 1e4;
            let vol = if r.perp_vol == 0.0 { NAN } else { r.perp_vol };
            r.perp_taker_share = r.perp_tbv / vol;
        }
        let perp_vol: Vec<f64> = spot.iter().map(|r| r.perp_vol).collect();
        let (pv_mean, pv_std) = rolling_mean_std(&perp_vol, 60, 60);
        let perp_close: Vec<f64> = spot.iter().map(|r| r.perp_close).collect();
        let perp_close_lag = shift(&perp_close, 60);
        let basis: Vec<f64> = spot.iter().map(|r| r.basis_bps).collect();
        let basis_lag = shift(&basis, 60);
        for i in 0..spot.len() {
            spot[i].perp_vol_z60 = (perp_vol[i] - pv_mean[i]) / pv_std[i];
            spot[i].perp_ret60 = perp_close[i] / perp_close_lag[i] - 1.0;
            spot[i].basis_chg60_bps = basis[i] - basis_lag[i];
        }

        // funding: sorted by calc_time, expanding z, merge_asof backward
        let mut fund: Vec<(i64, f64)> = Vec::new(); // (calc_time, rate)
        for m in ["08", "09"] {
            let path = perp_dir
                .join("fundingRate")
                .join(format!("SOLUSDT-fundingRate-2026-{m}.zip"));
            let data = unzip_p(&path)?;
            let lines = csv_lines(&data);
            let header = lines.first().copied().unwrap_or("");
            let ict = header_index(header, "calc_time")?;
            let irate = header_index(header, "last_funding_rate")?;
            for line in &lines[1..] {
                fund.push((parse_i64(field(line, ict)), parse_f64(field(line, irate))));
            }
        }
        fund.sort_by_key(|f| f.0);
        let rates: Vec<f64> = fund.iter().map(|f| f.1).collect();
        let mut fund_rows: Vec<(i64, f64, f64)> = Vec::new(); // (minute, rate, z)
        for i in 0..fund.len() {
            let win = &rates[..=i];
            let mean = win.iter().sum::<f64>() / win.len() as f64;
            let z = if win.len() >= 2 {
                let ss: f64 = win.iter().map(|v| (v - mean) * (v - mean)).sum();
                let std = (ss / (win.len() - 1) as f64).sqrt();
                (rates[i] - mean) / std
            } else {
                NAN
            };
            fund_rows.push((fund[i].0.div_euclid(60000), rates[i], z));
        }
        let fund_minutes: Vec<i64> = fund_rows.iter().map(|f| f.0).collect();
        for r in spot.iter_mut() {
            let pos = fund_minutes.partition_point(|&m| m <= r.minute);
            if pos > 0 {
                r.fund_last = fund_rows[pos - 1].1;
                r.fund_z = fund_rows[pos - 1].2;
            }
        }
    }
    println!(
        "perp merged nan basis {} fund nan {}",
        spot.iter().filter(|r| r.basis_bps.is_nan()).count(),
        spot.iter().filter(|r| r.fund_last.is_nan()).count()
    );

    // ---------- kraken ----------
    {
        #[derive(Default)]
        struct KAgg {
            vol: f64,
            buy: f64,
            sell: f64,
            mkt: f64,
            count: f64,
            pv: f64,
        }
        let mut km: HashMap<i64, KAgg> = HashMap::new();
        let mut n_trades = 0usize;
        let trades_path = krak_dir.join("SOLUSD.csv");
        let file = std::fs::File::open(&trades_path)
            .map_err(|e| format!("open {}: {e}", trades_path.display()))?;
        let mut reader = BufReader::with_capacity(1 << 20, file);
        let mut line = String::new();
        // header: timestamp,price,volume,type,order_type,...
        reader
            .read_line(&mut line)
            .map_err(|e| format!("read kraken trades: {e}"))?;
        loop {
            line.clear();
            let n = reader
                .read_line(&mut line)
                .map_err(|e| format!("read kraken trades: {e}"))?;
            if n == 0 {
                break;
            }
            let mut it = line.trim_end().split(',');
            let ts_s = it.next().unwrap_or("");
            let price_s = it.next().unwrap_or("");
            let vol_s = it.next().unwrap_or("");
            let type_s = it.next().unwrap_or("");
            let order_s = it.next().unwrap_or("");
            let ts = parse_f64(ts_s);
            if !(ts >= AUG1_S as f64 && ts < OCT1_S as f64) {
                continue;
            }
            n_trades += 1;
            let price = parse_f64(price_s);
            let volume = parse_f64(vol_s);
            let minute = (ts / 60.0).floor() as i64;
            let agg = km.entry(minute).or_default();
            agg.vol += volume;
            if type_s == "b" {
                agg.buy += volume;
            }
            if type_s == "s" {
                agg.sell += volume;
            }
            if order_s == "m" {
                agg.mkt += volume;
            }
            agg.count += 1.0;
            agg.pv += price * volume;
        }
        println!("kraken trades Aug-Sep {n_trades}");

        // candles headerless: ts_s,o,h,l,k_close,v,n
        let mut kc: HashMap<i64, f64> = HashMap::new();
        let candles_path = krak_dir.join("SOLUSD_1.csv");
        let data = std::fs::read(&candles_path)
            .map_err(|e| format!("read {}: {e}", candles_path.display()))?;
        for line in csv_lines(&data) {
            let ts_s = parse_f64(field(line, 0));
            if ts_s >= AUG1_S as f64 && ts_s < OCT1_S as f64 {
                let minute = (ts_s / 60.0).floor() as i64;
                kc.insert(minute, parse_f64(field(line, 4)));
            }
        }
        // km left-merge kc, then spot left-merge km: k_close only exists
        // for minutes present in the trades groupby.
        for r in spot.iter_mut() {
            if let Some(agg) = km.get(&r.minute) {
                r.k_vol = agg.vol;
                r.k_buy = agg.buy;
                r.k_sell = agg.sell;
                r.k_mkt = agg.mkt;
                r.k_count = agg.count;
                if let Some(&c) = kc.get(&r.minute) {
                    r.k_close = c;
                }
            }
        }
        let col = |f: fn(&Row) -> f64| -> Vec<f64> { spot.iter().map(f).collect() };
        let k_vol_60 = rolling_sum(&col(|r| r.k_vol), 60);
        let k_buy_60 = rolling_sum(&col(|r| r.k_buy), 60);
        let k_sell_60 = rolling_sum(&col(|r| r.k_sell), 60);
        let k_mkt_60 = rolling_sum(&col(|r| r.k_mkt), 60);
        let k_count_60 = rolling_sum(&col(|r| r.k_count), 60);
        let k_vol = col(|r| r.k_vol);
        let (kv_mean, kv_std) = rolling_mean_std(&k_vol, 60, 60);
        for i in 0..spot.len() {
            let r = &mut spot[i];
            r.k_vol_60 = k_vol_60[i];
            r.k_buy_60 = k_buy_60[i];
            r.k_sell_60 = k_sell_60[i];
            r.k_mkt_60 = k_mkt_60[i];
            r.k_count_60 = k_count_60[i];
            r.k_imb60 = (r.k_buy_60 - r.k_sell_60) / (r.k_buy_60 + r.k_sell_60);
            r.k_imb1 = (r.k_buy - r.k_sell) / (r.k_buy + r.k_sell);
            r.k_mkt_share60 = r.k_mkt_60 / r.k_vol_60;
            r.k_dev_bps = (r.k_close / r.close - 1.0) * 1e4;
            r.k_vol_z60 = (k_vol[i] - kv_mean[i]) / kv_std[i];
        }
    }
    println!(
        "kraken merged nan k_close {} of {}",
        spot.iter().filter(|r| r.k_close.is_nan()).count(),
        spot.len()
    );

    // ---------- OKX funding (Jun-Sep warmup) ----------
    {
        let mut ofund: Vec<(i64, f64)> = Vec::new(); // (funding_time, rate)
        for ym in ["2026-06", "2026-07", "2026-08", "2026-09"] {
            let path = okx_dir
                .join("funding")
                .join(format!("SOL-USDT-SWAP-fundingrates-{ym}.zip"));
            let data = unzip_p(&path)?;
            let lines = csv_lines(&data);
            let header = lines.first().copied().unwrap_or("");
            let irate = header_index(header, "funding_rate")?;
            let itime = header_index(header, "funding_time")?;
            for line in &lines[1..] {
                ofund.push((parse_i64(field(line, itime)), parse_f64(field(line, irate))));
            }
        }
        ofund.sort_by_key(|f| f.0);
        let rates: Vec<f64> = ofund.iter().map(|f| f.1).collect();
        let (roll_mean, roll_std) = rolling_mean_std(&rates, 90, 30);
        // streak of same-sign settlements
        let mut streaks: Vec<i64> = Vec::with_capacity(rates.len());
        let (mut cur, mut prev) = (0i64, 0i64);
        for &v in &rates {
            let sign = if v > 0.0 {
                1
            } else if v < 0.0 {
                -1
            } else {
                0
            };
            cur = if sign == prev && sign != 0 { cur + 1 } else { 1 };
            prev = sign;
            streaks.push(cur * sign);
        }
        #[derive(Clone, Copy)]
        struct OFund {
            minute: i64,
            rate: f64,
            z30: f64,
            chg3: f64,
            streak: f64,
        }
        let orows: Vec<OFund> = (0..ofund.len())
            .map(|i| OFund {
                minute: ofund[i].0.div_euclid(60000),
                rate: rates[i],
                z30: (rates[i] - roll_mean[i]) / roll_std[i],
                chg3: if i >= 3 { rates[i] - rates[i - 3] } else { NAN },
                streak: streaks[i] as f64,
            })
            .collect();
        let ominutes: Vec<i64> = orows.iter().map(|f| f.minute).collect();
        for r in spot.iter_mut() {
            let pos = ominutes.partition_point(|&m| m <= r.minute);
            if pos > 0 {
                let f = orows[pos - 1];
                r.okx_fund = f.rate;
                r.okx_fund_z30 = f.z30;
                r.okx_fund_chg3 = f.chg3;
                r.okx_fund_streak = f.streak;
            }
        }
    }
    println!(
        "okx funding merged nan {}",
        spot.iter().filter(|r| r.okx_fund.is_nan()).count()
    );

    // ---------- OKX L2 sampled train days, grid every 2 min ----------
    let sel_text = std::fs::read_to_string(okx_dir.join("l2_selection.json"))
        .map_err(|e| format!("read l2_selection.json: {e}"))?;
    let sel: Value =
        serde_json::from_str(&sel_text).map_err(|e| format!("parse l2_selection.json: {e}"))?;
    let train_days: Vec<String> = sel["selected_dates"]
        .as_array()
        .ok_or("l2_selection.json: selected_dates not an array")?
        .iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .filter(|d| d.as_str() < "2026-10-01")
        .collect();
    if train_days.len() != 24 {
        return Err(format!("assert failed: train_days {train_days:?}"));
    }
    let mut day_start: HashMap<String, i64> = HashMap::new();
    let mut grid_minutes: HashSet<i64> = HashSet::new();
    for d in &train_days {
        let parts: Vec<&str> = d.split('-').collect();
        let days = days_from_civil(
            parts[0].parse().map_err(|_| format!("bad date {d}"))?,
            parts[1].parse().map_err(|_| format!("bad date {d}"))?,
            parts[2].parse().map_err(|_| format!("bad date {d}"))?,
        );
        let base = days * 1440;
        day_start.insert(d.clone(), base);
        for k in (0..1440).step_by(2) {
            grid_minutes.insert(base + k);
        }
    }
    let min2idx: HashMap<i64, usize> = spot.iter().enumerate().map(|(i, r)| (r.minute, i)).collect();
    let mut grid_idx: Vec<usize> = grid_minutes
        .iter()
        .filter_map(|m| min2idx.get(m).copied())
        .filter(|&i| i >= 1440 && i < spot.len().saturating_sub(61))
        .collect();
    grid_idx.sort_unstable();
    println!(
        "okx grid candidate minutes {} long {} flat {}",
        grid_idx.len(),
        grid_idx.iter().filter(|&&i| spot[i].is_long).count(),
        grid_idx.iter().filter(|&&i| spot[i].is_flat).count()
    );

    let mut l2: HashMap<i64, L2Feat> = HashMap::new();
    for d in &train_days {
        let feats = l2_features(&okx_dir, d, day_start[d])?;
        l2.extend(feats);
    }
    println!("l2 total minutes {}", l2.len());
    // book pressure change 60m: imb20 now - imb20 60m ago
    let imb20_by_minute: HashMap<i64, f64> =
        l2.iter().map(|(&m, f)| (m, f.imb20)).collect();
    for (m, f) in l2.iter_mut() {
        f.imb20_chg60 = match imb20_by_minute.get(&(m - 60)) {
            Some(&prev) => f.imb20 - prev,
            None => NAN,
        };
    }

    // ---------- selection / rendering ----------
    let mut prior: HashSet<String> = HashSet::new();
    let v13_path = root.join("solana_trading_factory_8b/v13_work/upload/v13_pending.jsonl");
    let v13 = std::fs::read_to_string(&v13_path)
        .map_err(|e| format!("read {}: {e}", v13_path.display()))?;
    for line in v13.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let v: Value =
            serde_json::from_str(line).map_err(|e| format!("parse v13_pending line: {e}"))?;
        if let Some(text) = v["text"].as_str() {
            prior.insert(sha256_hex(text.as_bytes()));
        }
    }
    println!("v13 prior hashes {}", prior.len());
    let mut seen: HashSet<String> = prior;

    let mut stats: Vec<Value> = Vec::new();

    // 1 perp
    let perp_ctx = |r: &Row, _i: usize| -> Option<String> {
        if r.basis_bps.is_nan() || r.fund_last.is_nan() {
            return None;
        }
        Some(format!(
            "Binance perp monitor-only context: perp close {}, basis vs spot {} bps, basis change 60m {} bps, \
             mark deviation vs perp {} bps, perp past return 60m {}, futures volume {} SOL (z60 {}), \
             futures trades {}, taker-buy share {}, last settled funding {} (trailing z {}).",
            num(r.perp_close, 4),
            fmt_f(r.basis_bps, 2, true),
            fmt_f(r.basis_chg60_bps, 2, true),
            fmt_f(r.mark_dev_bps, 2, true),
            pct(r.perp_ret60, 3),
            num(r.perp_vol, 1),
            num(r.perp_vol_z60, 2),
            r.perp_count as i64,
            num(r.perp_taker_share, 3),
            pct(r.fund_last, 4),
            num(r.fund_z, 2),
        ))
    };
    stats.push(build(
        &spot,
        &mut seen,
        &out_dir,
        "perp_context",
        perp_ctx,
        |_, _| {
            "perp basis/funding/flow is treated as monitor-only crowding context, never a reason to leverage or short"
        },
        &elig,
        400,
        1100,
        15,
        1401,
    )?);

    // 2 kraken
    let krak_ctx = |r: &Row, _i: usize| -> Option<String> {
        if r.k_close.is_nan() || r.k_imb60.is_nan() {
            return None;
        }
        Some(format!(
            "Kraken SOL/USD flow context: Kraken close {} USD, deviation vs Binance spot {} bps, \
             buy/sell volume imbalance past 60m {} (buy {} vs sell {} SOL), 1m imbalance {}, \
             market-order share past 60m {}, trades past 60m {}, Kraken volume past 60m {} SOL (1m volume z60 {}).",
            num(r.k_close, 4),
            fmt_f(r.k_dev_bps, 2, true),
            num(r.k_imb60, 3),
            num(r.k_buy_60, 1),
            num(r.k_sell_60, 1),
            num(r.k_imb1, 3),
            num(r.k_mkt_share60, 3),
            r.k_count_60 as i64,
            num(r.k_vol_60, 1),
            num(r.k_vol_z60, 2),
        ))
    };
    stats.push(build(
        &spot,
        &mut seen,
        &out_dir,
        "kraken_flow",
        krak_ctx,
        |_, _| {
            "Kraken buy/sell flow and cross-venue deviation are context only and do not override spot trend plus cost hurdle"
        },
        &elig,
        400,
        1100,
        15,
        2402,
    )?);

    // 3 okx (grid idx only)
    let okx_ctx = |r: &Row, _i: usize| -> Option<String> {
        let f = l2.get(&r.minute)?;
        if r.okx_fund.is_nan() {
            return None;
        }
        let chg = if f.imb20_chg60.is_nan() {
            "n/a".to_string()
        } else {
            fmt_f(f.imb20_chg60, 3, true)
        };
        Some(format!(
            "OKX SOL-USDT-SWAP monitor-only context: last settled funding {} (30d z {}, change vs 3 settlements ago {}, \
             same-sign streak {}), L2 spread {} bps, book imbalance 5/20/100 levels {}/{}/{}, \
             depth ratio 20 {}, microprice deviation {} bps, imbalance-20 change 60m {}, \
             OKX mid deviation vs Binance spot {} bps.",
            pct(r.okx_fund, 4),
            num(r.okx_fund_z30, 2),
            pct(r.okx_fund_chg3, 4),
            r.okx_fund_streak as i64,
            fmt_f(f.spread_bps, 2, false),
            fmt_f(f.imb5, 3, true),
            fmt_f(f.imb20, 3, true),
            fmt_f(f.imb100, 3, true),
            fmt_f(f.depth_ratio20, 3, false),
            fmt_f(f.micro_dev_bps, 2, true),
            chg,
            fmt_f((f.mid / r.close - 1.0) * 1e4, 2, true),
        ))
    };
    stats.push(build(
        &spot,
        &mut seen,
        &out_dir,
        "okx_context",
        okx_ctx,
        |_, _| {
            "OKX funding crowding and L2 imbalance are monitor-only context, never a reason to leverage or short"
        },
        &grid_idx,
        350,
        1150,
        15,
        3403,
    )?);

    // ---------- holdout probe (Oct-Nov, scoring only) ----------
    let mut hold = load_spot(&spot_dir, &["10", "11"])?;
    add_base(&mut hold);
    println!(
        "holdout spot {} {} {} long cand {} flat cand {}",
        hold.len(),
        fmt_ts_pandas(hold.iter().map(|r| r.open_time_us).min().unwrap_or(0)),
        fmt_ts_pandas(hold.iter().map(|r| r.open_time_us).max().unwrap_or(0)),
        hold.iter().filter(|r| r.is_long).count(),
        hold.iter().filter(|r| r.is_flat).count()
    );
    let helig: Vec<usize> = (1440..hold.len().saturating_sub(61)).collect();
    let hl = pick(
        &helig.iter().copied().filter(|&i| hold[i].is_long).collect::<Vec<_>>(),
        100,
        5,
        4404,
    );
    let hf = pick(
        &helig.iter().copied().filter(|&i| hold[i].is_flat).collect::<Vec<_>>(),
        100,
        10,
        4405,
    );
    let mut prows: Vec<Value> = Vec::new();
    for (kind, idxs) in [("LONG", &hl), ("FLAT", &hf)] {
        for &i in idxs {
            let r = &hold[i];
            let epoch_s = r.open_time_us.div_euclid(1_000_000);
            let prompt = format!(
                "Instruction: Paper-only SOL spot decision, long/flat only, no leverage or shorting. Using only the past snapshot, choose LONG or FLAT.\n\
                 Snapshot {}: spot close {} USDT. Past spot returns 15m {}, 60m {}, 240m {}, 1440m {}. \
                 Realised volatility 60m {}; ATR14 {}; Bollinger width {}; RSI14 {}; EMA12-26 spread {}.",
                fmt_ts_minute(epoch_s),
                num(r.close, 4),
                pct(r.return_15m, 3),
                pct(r.return_60m, 3),
                pct(r.return_240m, 3),
                pct(r.return_1440m, 3),
                pct(r.realized_vol_60m, 3),
                pct(r.atr_14m_pct, 3),
                pct(r.bb_width_20, 3),
                num(r.rsi_14, 1),
                pct(r.ema_spread, 3),
            );
            if prompt.contains("target_")
                || prompt.to_lowercase().contains("forward")
                || prompt.contains("Response")
            {
                return Err("assert failed: leakage in holdout probe".into());
            }
            let mut m = Map::new();
            m.insert("text".into(), Value::String(prompt));
            m.insert("label".into(), Value::String(kind.into()));
            m.insert("ts".into(), Value::String(fmt_ts_iso(epoch_s)));
            prows.push(Value::Object(m));
        }
    }
    PyRandom::new(4406).shuffle(&mut prows);
    let mut pdata = String::new();
    for row in &prows {
        pdata.push_str(&py_dumps_no_ascii(row));
        pdata.push('\n');
    }
    let ppath = out_dir.join("holdout_probe.jsonl");
    std::fs::write(&ppath, &pdata).map_err(|e| format!("write {}: {e}", ppath.display()))?;
    let pstat = stats_value(
        "holdout_probe",
        prows.len(),
        prows.iter().filter(|r| r["label"] == "LONG").count(),
        prows.iter().filter(|r| r["label"] == "FLAT").count(),
        pdata.len(),
        &sha256_hex(pdata.as_bytes()),
        None,
    );
    print_stats(&pstat);

    if let Some(stats_path) = &stats_out {
        let mut root_obj = Map::new();
        root_obj.insert("slices".into(), Value::Array(stats));
        root_obj.insert("probe".into(), pstat);
        let text = py_dumps_indent1(&Value::Object(root_obj));
        let mut f = std::fs::File::create(stats_path)
            .map_err(|e| format!("create {}: {e}", stats_path.display()))?;
        f.write_all(text.as_bytes())
            .map_err(|e| format!("write {}: {e}", stats_path.display()))?;
    }
    println!("DONE");
    Ok(0)
}
