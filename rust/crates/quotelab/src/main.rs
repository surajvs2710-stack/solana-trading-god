use quotelab::*;
use std::path::PathBuf;
use std::process::exit;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("");
    let opt = |name: &str, def: f64| -> f64 {
        args.iter().position(|a| a == &format!("--{}", name))
            .and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(def)
    };
    let opt_path = |name: &str, def: PathBuf| -> PathBuf {
        args.iter().position(|a| a == &format!("--{}", name))
            .and_then(|i| args.get(i + 1)).map(PathBuf::from).unwrap_or(def)
    };
    let log_file = opt_path("log-file", default_log_file());
    let analysis_file = opt_path("analysis-file", default_analysis_file());
    match cmd {
        "probe" => {
            let rec = sample_cycle(0, true, &log_file);
            println!("{}", serde_json::to_string_pretty(&rec).unwrap());
        }
        "sample" => sample(opt("minutes", 10.0), opt("interval", 20.0), &log_file),
        "analyse" => match analyse(&log_file, &analysis_file) {
            Ok(out) => println!("{}", serde_json::to_string_pretty(&out).unwrap()),
            Err(e) => { eprintln!("Error: {}", e); exit(1); }
        },
        _ => {
            println!("usage: quotelab probe | sample [--minutes N] [--interval S] | analyse [--log-file P] [--analysis-file P]");
            exit(1);
        }
    }
}
