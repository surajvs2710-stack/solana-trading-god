//! Ordered fallback client for OpenAI-compatible chat providers.
//!
//! Routes are tried in file order. The shipped `routes.example.json`
//! contains placeholder routes only; copy it to `routes.json` (git-ignored)
//! with your own providers, or point `PROVIDER_ROUTES_FILE` at your file.
//! Keys are read from environment variables named by each route's
//! `key_env` — never printed, never in argv (curl config file chmod 600,
//! deleted after each call).
//!
//! Optional local gateway: set `MODEL_ROUTE_BASE_URL` (default
//! http://127.0.0.1:8642/v1), `MODEL_ROUTE_API_KEY`, and
//! `MODEL_ROUTE_MODELS` (comma-separated model names) to append gateway
//! routes after the direct routes.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

#[derive(Clone, Debug, PartialEq)]
pub struct Route { pub label: String, pub base: String, pub key_env: String, pub model: String }

/// Parse a routes file: a JSON array of {label, base, key_env, model},
/// or an object with a "routes" array of the same shape.
pub fn parse_routes(text: &str) -> Vec<Route> {
    let v: Value = serde_json::from_str(text).unwrap_or_else(|_| json!([]));
    let arr = v.as_array().cloned()
        .or_else(|| v["routes"].as_array().cloned())
        .unwrap_or_default();
    arr.iter().filter_map(|r| Some(Route {
        label: r["label"].as_str()?.into(),
        base: r["base"].as_str()?.into(),
        key_env: r["key_env"].as_str()?.into(),
        model: r["model"].as_str()?.into(),
    })).collect()
}

/// Direct routes in fallback order: `$PROVIDER_ROUTES_FILE`, else a
/// `routes.json` beside this crate / in the working directory if present,
/// else the shipped placeholder example routes.
pub fn direct_routes() -> Vec<Route> {
    if let Ok(p) = std::env::var("PROVIDER_ROUTES_FILE") {
        if let Ok(text) = fs::read_to_string(&p) { return parse_routes(&text); }
    }
    for p in ["rust/crates/provider-client/routes.json", "routes.json"] {
        if let Ok(text) = fs::read_to_string(p) { return parse_routes(&text); }
    }
    parse_routes(include_str!("../routes.example.json"))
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

/// Process environment, topped up (setdefault semantics) from any files
/// listed in `PROVIDER_ENV_FILES` (comma-separated) and a local `.env`.
pub fn load_env() -> HashMap<String, String> {
    let mut env: HashMap<String, String> = std::env::vars().collect();
    if let Ok(list) = std::env::var("PROVIDER_ENV_FILES") {
        for p in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            load_env_file(Path::new(p), &mut env);
        }
    }
    load_env_file(Path::new(".env"), &mut env);
    env
}

/// Gateway model names from `MODEL_ROUTE_MODELS` (comma-separated).
pub fn harness_models(env: &HashMap<String, String>) -> Vec<String> {
    env.get("MODEL_ROUTE_MODELS").map(|s| s.split(',')
        .map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).collect())
        .unwrap_or_default()
}

pub struct ResolvedRoute { pub label: String, pub base: String, pub key: String, pub model: String }

pub fn resolve_routes(env: &HashMap<String, String>) -> Vec<ResolvedRoute> {
    let mut out: Vec<ResolvedRoute> = direct_routes().into_iter()
        .filter_map(|r| env.get(&r.key_env).filter(|k| !k.is_empty()).map(|k| ResolvedRoute {
            label: format!("direct:{}", r.label), base: r.base, key: k.clone(), model: r.model }))
        .collect();
    let base = env.get("MODEL_ROUTE_BASE_URL").cloned()
        .unwrap_or_else(|| "http://127.0.0.1:8642/v1".into()).trim_end_matches('/').to_string();
    let key = env.get("MODEL_ROUTE_API_KEY").cloned().unwrap_or_default();
    for m in harness_models(env) {
        out.push(ResolvedRoute { label: format!("harness:{}", m), base: base.clone(),
            key: key.clone(), model: m });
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
