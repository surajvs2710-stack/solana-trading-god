use std::path::PathBuf;
use teacher_gen::{run_lane, self_test, Lane, Opts};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut opts = Opts {
        snapshots: PathBuf::new(), out_dir: PathBuf::new(), target: 2000, live: false,
        pilot: false, pilot_into_slice: false, max_calls: None, max_attempts: 3,
        courtesy_s: 3.0, max_retries: 2, allow_prefix: false,
    };
    let mut lanes: Vec<Lane> = Vec::new();
    let mut i = 0;
    let val = |i: &mut usize| -> String { *i += 1; args.get(*i).cloned().unwrap_or_default() };
    while i < args.len() {
        match args[i].as_str() {
            "--self-test" => std::process::exit(self_test()),
            "--validate-slice" => { val(&mut i); }
            "--snapshots" => opts.snapshots = PathBuf::from(val(&mut i)),
            "--out-dir" => opts.out_dir = PathBuf::from(val(&mut i)),
            "--lane" => match Lane::parse(&val(&mut i)) {
                Ok(l) => lanes.push(l),
                Err(e) => { eprintln!("{e}"); std::process::exit(2); }
            },
            "--target" => opts.target = val(&mut i).parse().unwrap_or(2000),
            "--live" => opts.live = true,
            "--pilot" => opts.pilot = true,
            "--pilot-into-slice" => opts.pilot_into_slice = true,
            "--max-calls" => opts.max_calls = val(&mut i).parse().ok(),
            "--max-attempts" => opts.max_attempts = val(&mut i).parse().unwrap_or(3),
            "--courtesy-seconds" => opts.courtesy_s = val(&mut i).parse().unwrap_or(3.0),
            "--max-retries" => opts.max_retries = val(&mut i).parse().unwrap_or(2),
            "--allow-served-model-prefix" => opts.allow_prefix = true,
            "--help" | "-h" => {
                println!("teacher-gen --snapshots P --out-dir D [--lane name:even|odd|all|range:a-b|list:path:ENV_PREFIX]... [--live] [--pilot] [--target N] [--max-calls N] [--max-attempts N] [--courtesy-seconds S] [--max-retries N] [--allow-served-model-prefix] [--self-test]\nDry-run default. Max 2 lanes (2 keys parallel). Env per lane: PREFIX_BASE_URL/API_KEY/MODEL. Shadow only: live teacher_bakeoff out-dir refused.");
                return;
            }
            other => { eprintln!("unknown arg {other}"); std::process::exit(2); }
        }
        i += 1;
    }
    if let Some(pos) = args.iter().position(|a| a == "--validate-slice") {
        // --validate-slice SLICE --snapshots P : re-validate accepted rows
        let slice = PathBuf::from(args.get(pos+1).cloned().unwrap_or_default());
        let (rows, _) = teacher_gen::load_snapshots(&opts.snapshots, &teacher_gen::Selector::All).unwrap();
        let by_hash: std::collections::HashMap<String, teacher_gen::Snap> =
            rows.into_iter().map(|r| (r.hash.clone(), r)).collect();
        let (accepted, _) = teacher_gen::load_jsonl_resume(&slice).unwrap();
        let mut ok = 0; let mut bad: std::collections::BTreeMap<String, i64> = Default::default();
        for r in &accepted {
            let snap = &by_hash[r["snapshot_sha256"].as_str().unwrap_or("")];
            let text = r["text"].as_str().unwrap_or("");
            let trace = text.split("\nResponse: ").nth(1).unwrap_or("");
            match teacher_gen::validate(trace, &snap.snapshot, &snap.label, None, None, false) {
                None => ok += 1,
                Some(reason) => *bad.entry(reason.split(':').next().unwrap_or("?").into()).or_default() += 1,
            }
        }
        println!("validate-slice {} rows={} ok={} bad={:?}", slice.display(), accepted.len(), ok, bad);
        return;
    }
    if opts.snapshots.as_os_str().is_empty() || opts.out_dir.as_os_str().is_empty() {
        eprintln!("--snapshots and --out-dir required (shadow only)"); std::process::exit(2);
    }
    if lanes.is_empty() {
        lanes.push(Lane::parse("inception:even:TEACHER").unwrap());
    }
    if lanes.len() > 2 {
        eprintln!("max 2 lanes parallel (2 keys design)"); std::process::exit(2);
    }
    // Shadow only: refuse the live bakeoff dir (canonicalized).
    let canon = |p: &PathBuf| std::fs::canonicalize(p).unwrap_or_else(|_| {
        let abs = if p.is_absolute() { p.clone() } else { std::env::current_dir().unwrap().join(p) };
        abs
    });
    let out_canon = canon(&opts.out_dir);
    if out_canon.ends_with("teacher_bakeoff") {
        eprintln!("refusing live teacher_bakeoff out-dir (shadow only)"); std::process::exit(2);
    }
    if let Err(e) = std::fs::create_dir_all(&opts.out_dir) {
        eprintln!("{e}"); std::process::exit(2);
    }
    opts.snapshots = canon(&opts.snapshots);
    opts.out_dir = out_canon;
    // 2 keys parallel: one thread per lane.
    let handles: Vec<_> = lanes.into_iter().map(|lane| {
        let o = opts.clone();
        std::thread::spawn(move || run_lane(&lane, &o))
    }).collect();
    let mut code = 0;
    for h in handles {
        match h.join() {
            Ok(Ok(c)) => code = code.max(c),
            Ok(Err(e)) => { eprintln!("{e}"); code = code.max(2); }
            Err(_) => { eprintln!("lane thread panicked"); code = code.max(2); }
        }
    }
    std::process::exit(code);
}
