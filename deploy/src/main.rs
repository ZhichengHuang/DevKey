use devkey_site::{generate, site};
use std::{env, path::Path, process::ExitCode};

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.first().is_some_and(|s| s == "prepare" || s == "check") {
        return match site::run(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("{message}");
                ExitCode::FAILURE
            }
        };
    }
    if let [zone, dir] = args.as_slice() {
        let zone = zone.to_str().unwrap_or_default();
        return match generate(zone, Path::new(dir)) {
            Ok(()) => {
                println!(
                    "Created offline templates for {}. No resources were provisioned. Follow deploy/README.md before use.",
                    zone.to_ascii_lowercase()
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("Could not create templates ({e}). Use a new output directory.");
                ExitCode::FAILURE
            }
        };
    }
    eprintln!(
        "Usage: devkey-site example.com NEW_OUTPUT_DIRECTORY\n{}",
        site::USAGE
    );
    ExitCode::FAILURE
}
