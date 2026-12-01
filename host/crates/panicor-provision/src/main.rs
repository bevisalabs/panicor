//! panicor-provision: the provisioning commands on stdin/stdout (the code: `cli.rs` in the
//! library, which panicorctl runs in-process).

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let stdin = std::io::stdin();
    match panicor_provision::cli::run(&args, &mut stdin.lock(), &mut std::io::stdout()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}
