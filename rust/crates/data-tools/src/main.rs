use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (cmd, rest) = match args.split_first() {
        Some((c, r)) => (c.as_str(), r),
        None => {
            eprintln!(
                "usage: data-tools <build-audit-dataset|build-v15|build-v14-slices|score-teachers> [args]"
            );
            return ExitCode::from(2);
        }
    };
    let result = match cmd {
        "build-audit-dataset" => data_tools::audit_dataset::run(rest),
        "build-v15" => data_tools::build_v15::run(rest),
        "build-v14-slices" => data_tools::build_v14::run(rest),
        "score-teachers" => data_tools::score_teachers::run(rest),
        other => Err(format!("unknown subcommand: {other}")),
    };
    match result {
        Ok(code) => ExitCode::from(code as u8),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}
