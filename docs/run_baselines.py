#!/usr/bin/env python3
"""CPU baseline ladder for Solana Trading God (paper-only, deterministic).

Train: Aug-Sep 2026 snapshots (factory-data/v15_work/teacher_snapshots/snapshots.jsonl,
2,067 rows, natural prevalence 167 LONG / 1,900 FLAT). Features = the 9
past-only snapshot features (close excluded as level). Labels deterministic:
LONG iff trend_up AND fwd60 > 0.63% (0.53% round trip + 0.10% slippage).

Holdout: v14_work/slices/holdout_probe.jsonl (200 rows, 100/100, Oct-Nov
2026) scored ONCE, never trained on. Forward 60m return for net-expectancy
scoring computed from Binance SOLUSDT 1m archives (scoring only).
Purge: any train row whose 60m label window reaches the holdout period
(ts >= 2026-09-30T23:00Z) is dropped; holdout starts 2026-10-02.

Models: always-FLAT, always-LONG, deterministic trend rule (ex-ante part of
label rule), logistic regression, HistGradientBoosting (LightGBM/CatBoost
not installed locally). Class-balanced weighting for ML models.
Net return per LONG = fwd60_pct - 0.63. Expected net = mean over all rows.
"""
import io, json, os, re, zipfile
from collections import Counter
from datetime import datetime, timedelta, timezone
from pathlib import Path

import numpy as np
from sklearn.ensemble import HistGradientBoostingClassifier
from sklearn.linear_model import LogisticRegression
from sklearn.pipeline import make_pipeline
from sklearn.preprocessing import StandardScaler

ROOT = Path(__file__).resolve().parent.parent
TRAIN_SRC = ROOT / "factory-data/v15_work/teacher_snapshots/snapshots.jsonl"
HOLDOUT_SRC = ROOT / "factory-data/v14_work/slices/holdout_probe.jsonl"
AUDIT_SRC = ROOT / "factory-data/kaggle_benchmarks/audit_dataset.jsonl"
BINANCE_DIR = Path(os.environ.get("BINANCE_1M_DIR", ROOT / "data/binance_solusdt_1m_2026"))
COST_PCT = 0.63  # 0.53 round trip + 0.10 slippage

SNAP_RE = re.compile(
    r"Snapshot (?P<ts>\d{4}-\d{2}-\d{2} \d{2}:\d{2}) UTC: spot close (?P<close>[\d.]+) USDT\. "
    r"Past spot returns 15m (?P<r15>[+-][\d.]+)%, 60m (?P<r60>[+-][\d.]+)%, "
    r"240m (?P<r240>[+-][\d.]+)%, 1440m (?P<r1440>[+-][\d.]+)%\. "
    r"Realised volatility 60m (?P<vol>[+-][\d.]+)%; ATR14 (?P<atr>[+-][\d.]+)%; "
    r"Bollinger width (?P<bb>[+-][\d.]+)%; RSI14 (?P<rsi>[\d.]+); "
    r"EMA12-26 spread (?P<ema>[+-][\d.]+)%\.")
FEATS = ["r15", "r60", "r240", "r1440", "vol", "atr", "bb", "rsi", "ema"]


def parse(snapshot):
    m = SNAP_RE.search(snapshot)
    assert m, snapshot[:120]
    g = m.groupdict()
    return np.array([float(g[k]) for k in FEATS]), g


def trend_up(x):
    # ex-ante part of label rule: r60>0.2%, r240>0.5%, ema>0.05%, RSI 55-72
    d = dict(zip(FEATS, x))
    return (d["r60"] > 0.2) & (d["r240"] > 0.5) & (d["ema"] > 0.05) & (55 <= d["rsi"] <= 72)


def load_binance_closes():
    closes = {}
    for month in ("2026-10", "2026-11"):
        zpath = BINANCE_DIR / f"SOLUSDT-1m-{month}.zip"
        with zipfile.ZipFile(zpath) as z:
            name = z.namelist()[0]
            with z.open(name) as f:
                for line in io.TextIOWrapper(f):
                    p = line.strip().split(",")
                    if not p[0].isdigit():
                        continue  # header
                    ts_ms = int(p[0])
                    if ts_ms > 10**14:  # microseconds
                        ts_ms //= 1000
                    closes[ts_ms // 60000] = float(p[4])  # close, minute epoch
    return closes


def metrics(y, pred, fwd):
    y, pred, fwd = np.asarray(y), np.asarray(pred), np.asarray(fwd, float)
    tp = int(((pred == 1) & (y == 1)).sum()); fp = int(((pred == 1) & (y == 0)).sum())
    fn = int(((pred == 0) & (y == 1)).sum()); tn = int(((pred == 0) & (y == 0)).sum())
    rec = tp / (tp + fn) if tp + fn else 0.0
    prec = tp / (tp + fp) if tp + fp else 0.0
    flat_rec = tn / (tn + fp) if tn + fp else 0.0
    net = np.where(pred == 1, fwd - COST_PCT, 0.0)
    return {
        "n": int(len(y)), "longs_taken": int(pred.sum()),
        "tp": tp, "fp": fp, "fn": fn, "tn": tn,
        "balanced_acc": round((rec + flat_rec) / 2, 4),
        "long_recall": round(rec, 4), "long_precision": round(prec, 4),
        "flat_recall": round(flat_rec, 4),
        "exp_net_pct_per_decision": round(float(net.mean()), 4),
        "exp_net_pct_per_long": round(float(net[pred == 1].mean()), 4) if pred.sum() else None,
        "total_net_pct": round(float(net.sum()), 3),
    }


def main():
    train_rows = [json.loads(l) for l in TRAIN_SRC.read_text().splitlines() if l.strip()]
    assert all("2026-08-01" <= r["ts"] < "2026-10-01" for r in train_rows)
    purge_cut = "2026-09-30T23:00:00Z"
    kept = [r for r in train_rows if r["ts"] < purge_cut]
    print(f"train rows {len(train_rows)} -> {len(kept)} after 60m purge "
          f"({len(train_rows)-len(kept)} dropped)")
    Xtr = np.array([parse(r["snapshot"])[0] for r in kept])
    ytr = np.array([r["label"] == "LONG" for r in kept], int)
    fwd_tr = np.array([r["fwd60_pct"] for r in kept], float)
    print("train prevalence", Counter(ytr.tolist()))

    hold_rows = [json.loads(l) for l in HOLDOUT_SRC.read_text().splitlines() if l.strip()]
    assert all("2026-10-01" <= r["ts"] < "2026-12-01" for r in hold_rows)
    Xho = np.array([parse(r["text"])[0] for r in hold_rows])
    yho = np.array([r["label"] == "LONG" for r in hold_rows], int)
    closes = load_binance_closes()
    fwd_ho = []
    for r in hold_rows:
        dt = datetime.strptime(r["ts"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
        m0 = int(dt.timestamp()) // 60
        c0, c1 = closes[m0], closes[m0 + 60]
        fwd_ho.append((c1 / c0 - 1) * 100)
    fwd_ho = np.array(fwd_ho)
    # label-consistency check (scoring only): LONG => trend_up and fwd>0.63
    tu_ho = np.array([trend_up(x) for x in Xho])
    bad = int(((yho == 1) & ~(tu_ho & (fwd_ho > COST_PCT))).sum())
    print(f"holdout {len(hold_rows)} prevalence {Counter(yho.tolist())}; "
          f"LONG label inconsistencies vs recomputed fwd: {bad}")

    audit_rows = [json.loads(l) for l in AUDIT_SRC.read_text().splitlines() if l.strip()]
    Xau = np.array([[r["model_visible"]["features"][k] for k in
                     ["return_15m_pct", "return_60m_pct", "return_240m_pct",
                      "return_1440m_pct", "realised_vol_60m_pct", "atr14_pct",
                      "bollinger_width_pct", "rsi14", "ema12_26_spread_pct"]]
                    for r in audit_rows])
    yau = np.array([r["scoring_only"]["deterministic_label"] == "LONG"
                    for r in audit_rows], int)
    # audit fwd from train source by timestamp (in-sample context only)
    fwd_by_ts = {r["ts"]: r["fwd60_pct"] for r in train_rows}
    fwd_au = np.array([fwd_by_ts[r["scoring_only"]["source_ts"]] for r in audit_rows])

    w = np.where(ytr == 1, len(ytr) / (2 * ytr.sum()),
                 len(ytr) / (2 * (len(ytr) - ytr.sum())))
    models = {
        "always_flat": lambda X: np.zeros(len(X), int),
        "always_long": lambda X: np.ones(len(X), int),
        "trend_rule": lambda X: np.array([trend_up(x) for x in X], int),
    }
    lr = make_pipeline(StandardScaler(),
                       LogisticRegression(max_iter=1000, class_weight="balanced"))
    lr.fit(Xtr, ytr)
    models["logistic_regression"] = lambda X: lr.predict(X)
    gb = HistGradientBoostingClassifier(max_iter=300, learning_rate=0.05,
                                        max_depth=3, random_state=20261214)
    gb.fit(Xtr, ytr, sample_weight=w)
    models["hist_gradient_boosting"] = lambda X: gb.predict(X)

    atr = Xtr[:, FEATS.index("atr")]
    q1, q2 = np.quantile(atr, [1/3, 2/3])
    regimes = {
        "atr_low": Xho[:, FEATS.index("atr")] <= q1,
        "atr_mid": (Xho[:, FEATS.index("atr")] > q1) & (Xho[:, FEATS.index("atr")] <= q2),
        "atr_high": Xho[:, FEATS.index("atr")] > q2,
        "trend_up": tu_ho, "not_trend_up": ~tu_ho,
    }

    results = {"train_n": len(kept), "train_long": int(ytr.sum()),
               "holdout_n": len(hold_rows), "holdout_long": int(yho.sum()),
               "atr_terciles_pct": [round(float(q1), 4), round(float(q2), 4)],
               "holdout": {}, "audit_insample": {}, "holdout_regimes": {}}
    for name, fn in models.items():
        results["holdout"][name] = metrics(yho, fn(Xho), fwd_ho)
        results["audit_insample"][name] = metrics(yau, fn(Xau), fwd_au)
        results["holdout_regimes"][name] = {
            rn: metrics(yho[mask], fn(Xho)[mask], fwd_ho[mask])
            for rn, mask in regimes.items() if mask.sum() >= 10}
        # prevalence-reweighted expected net: holdout is balanced 100/100,
        # natural train prevalence is 167/2067 LONG; reweight rows by class
        p_long = float(ytr.mean())
        row_w = np.where(yho == 1, p_long / yho.sum(),
                         (1 - p_long) / (len(yho) - yho.sum()))
        net_ho = np.where(fn(Xho) == 1, fwd_ho - COST_PCT, 0.0)
        results["holdout"][name]["exp_net_pct_per_decision_prev_reweighted"] = \
            round(float((row_w * net_ho).sum()), 4)
        print(name, results["holdout"][name])

    out = Path(__file__).parent / "results.json"
    out.write_text(json.dumps(results, indent=2))
    print("wrote", out)


if __name__ == "__main__":
    main()
