use provider_client::*;
use std::io::Read;
use std::process::exit;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(|s| s.as_str()) == Some("routes") {
        // Labels/models only — never keys.
        for r in resolve_routes(&load_env()) { println!("{}\t{}", r.label, r.model); }
        return;
    }
    let mut model: Option<String> = None;
    if let Some(i) = args.iter().position(|a| a == "--model") {
        model = args.get(i + 1).cloned();
        args.drain(i..=(i + 1).min(args.len() - 1));
    }
    let prompt = if !args.is_empty() { args.join(" ") } else {
        let mut s = String::new();
        let _ = std::io::stdin().read_to_string(&mut s);
        s.trim().to_string()
    };
    if prompt.is_empty() {
        eprintln!("usage: provider-client 'prompt'");
        exit(2);
    }
    let env = load_env();
    let routes: Vec<ResolvedRoute> = match &model {
        Some(m) => vec![ResolvedRoute {
            label: format!("cli:{}", m),
            base: env.get("MODEL_ROUTE_BASE_URL").cloned()
                .unwrap_or_else(|| "http://127.0.0.1:8642/v1".into())
                .trim_end_matches('/').to_string(),
            key: env.get("MODEL_ROUTE_API_KEY").cloned().unwrap_or_default(),
            model: m.clone(),
        }],
        None => resolve_routes(&env),
    };
    let mut last = String::new();
    for r in &routes {
        match ask(r, &prompt) {
            Ok((txt, usage, used)) => {
                println!("{}", txt);
                eprintln!("\n[provider-client: route={} model={} usage={}]", r.label, used, usage);
                return;
            }
            Err(e) => {
                eprintln!("[provider-client: {} failed: {}]", r.label, e);
                last = e;
            }
        }
    }
    eprintln!("all models failed: {}", last);
    exit(1);
}
