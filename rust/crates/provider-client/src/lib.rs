//! Rust port of ~/workspace/bin/ask-free (105 LOC) — locked perfect-fallback
//! route order (Suraj 2026-11-27) preserved in routes.json, extracted from
//! the Python source. Keys read from env files at runtime, never printed,
//! never in argv (curl config file chmod 600, deleted after each call).

use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

#[derive(Clone, Debug, PartialEq)]
pub struct Route { pub label: String, pub base: String, pub key_env: String, pub model: String }

pub fn direct_routes() -> Vec<Route> {
    let v: Value = serde_json::from_str(include_str!("../routes.json")).unwrap();
    v.as_array().unwrap().iter().map(|r| Route {
        label: r["label"].as_str().unwrap().into(),
        base: r["base"].as_str().unwrap().into(),
        key_env: r["key_env"].as_str().unwrap().into(),
        model: r["model"].as_str().unwrap().into(),
    }).collect()
}

/// Python load_env_file: setdefault semantics, strip quotes, skip comments.
pub fn load_env_file(path: &Path, env: &mut HashMap<String, String>) {
    if let Ok(text) = fs::read_to_string(path) {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || !line.contains('=') { continue; }
            let (k, v) = line.split_once('=').unwrap();
            env.entry(k.trim().to_string())
                .or_insert_with(|| v.trim().trim_matches('"').trim_matches('\'').to_string());
        }
    }
}

pub fn load_env() -> HashMap<String, String> {
    let mut env: HashMap<String, String> = std::env::vars().collect();
    let home = std::env::var("HOME").unwrap_or_default();
    load_env_file(Path::new(&format!("{}/workspace/env/model-routes.env", home)), &mut env);
    load_env_file(Path::new(&format!("{}/workspace/deepseek-harness/.env", home)), &mut env);
    env
}

pub const HARNESS_MODELS: [&str; 4] = ["agnes/agnes-3.0-flash", "deepseek-harness",
    "llm7/DeepSeek-V4-Flash-0731", "tokenharbor/deepseek-v4.1-flash"];

pub struct ResolvedRoute { pub label: String, pub base: String, pub key: String, pub model: String }

pub fn resolve_routes(env: &HashMap<String, String>) -> Vec<ResolvedRoute> {
    let mut out: Vec<ResolvedRoute> = direct_routes().into_iter()
        .filter_map(|r| env.get(&r.key_env).filter(|k| !k.is_empty()).map(|k| ResolvedRoute {
            label: format!("direct:{}", r.label), base: r.base, key: k.clone(), model: r.model }))
        .collect();
    let base = env.get("MODEL_ROUTE_BASE_URL").cloned()
        .unwrap_or_else(|| "http://127.0.0.1:8642/v1".into()).trim_end_matches('/').to_string();
    let key = env.get("MODEL_ROUTE_API_KEY").cloned().unwrap_or_default();
    for m in HARNESS_MODELS {
        out.push(ResolvedRoute { label: format!("harness:{}", m), base: base.clone(),
            key: key.clone(), model: m.into() });
    }
    out
}

pub fn payload(model: &str, prompt: &str) -> Value {
    json!({"model": model, "messages": [{"role": "user", "content": prompt}], "max_tokens": 1200})
}

/// Python ask() response handling: error key / empty content raise.
pub fn parse_response(j: &Value, model: &str) -> Result<(String, Value, String), String> {
    if let Some(e) = j.get("error") { return Err(e.to_string()); }
    let txt = j["choices"][0]["message"]["content"].as_str().unwrap_or("").trim().to_string();
    if txt.is_empty() { return Err("empty content".into()); }
    Ok((txt, j.get("usage").cloned().unwrap_or_else(|| json!({})),
        j.get("model").and_then(|m| m.as_str()).unwrap_or(model).to_string()))
}

pub fn ask(route: &ResolvedRoute, prompt: &str) -> Result<(String, Value, String), String> {
    let dir = std::env::temp_dir();
    let uniq = format!("provider-client-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos()).unwrap_or(0));
    let cfg_path = dir.join(format!("{}.cfg", uniq));
    let data_path = dir.join(format!("{}.json", uniq));
    let cleanup = |a: &Path, b: &Path| { let _ = fs::remove_file(a); let _ = fs::remove_file(b); };
    let write600 = |p: &Path, content: &str| -> Result<(), String> {
        let mut f = fs::File::create(p).map_err(|e| e.to_string())?;
        f.set_permissions(fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
        f.write_all(content.as_bytes()).map_err(|e| e.to_string())
    };
    let cfg = format!("url = \"{}/chat/completions\"\nheader = \"Authorization: Bearer {}\"\nheader = \"Content-Type: application/json\"\ndata-binary = \"@{}\"\nmax-time = 40\nsilent\n",
        route.base, route.key, data_path.display());
    if let Err(e) = write600(&data_path, &payload(&route.model, prompt).to_string())
        .and_then(|_| write600(&cfg_path, &cfg)) {
        cleanup(&cfg_path, &data_path);
        return Err(e);
    }
    let out = Command::new("curl").args(["-K", &cfg_path.to_string_lossy()]).output();
    cleanup(&cfg_path, &data_path);
    let out = out.map_err(|e| e.to_string())?;
    let j: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("non_json response (curl exit {:?}): {}", out.status.code(), e))?;
    parse_response(&j, &route.model)
}
