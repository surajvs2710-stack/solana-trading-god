//! Dry-run CLI: prints config + lock evaluation. Never sends/signs.
use desk_core::*;
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;

fn main() {
    let base = std::env::args().nth(1).map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("workspace/solana_bot_live"));
    let env: HashMap<String, String> = std::env::vars().collect();
    match Config::from_env(&env, &base) {
        Ok(cfg) => {
            let locks = match assert_live_allowed(&cfg, &env, None) {
                Ok(v) => json!({"allowed": true, "detail": v}),
                Err(e) => json!({"allowed": false, "reason": e}),
            };
            println!("{}", serde_json::to_string_pretty(&json!({
                "dryRunOnly": true, "config": cfg.to_json(false),
                "killSwitchOn": cfg.kill_switch_on(),
                "backtestGatePass": cfg.backtest_gate_pass(),
                "selectLiveStrategy": select_live_strategy(&cfg),
                "assertLiveAllowed": locks,
            })).unwrap());
        }
        Err(e) => { eprintln!("config error: {}", e); std::process::exit(1); }
    }
}
