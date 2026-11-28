#[path = "../cli.rs"]
mod cli;

use cinch_core::model::ArchiveFormat;

use crate::cli::{LaunchMode, ProgressTaskKind, dispatch_args, run_quick_extract, run_quick_pack};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        let _ = dispatch_args(&["--help".to_string()]);
        return;
    }
    match dispatch_args(&args) {
        LaunchMode::CliDone(code) => std::process::exit(code),
        LaunchMode::ProgressTask(task) => {
            let code = match task {
                ProgressTaskKind::ExtractToFolder { archive } => run_quick_extract(&archive, true),
                ProgressTaskKind::ExtractHere { archive } => run_quick_extract(&archive, false),
                ProgressTaskKind::QuickZip { paths } => {
                    run_quick_pack(&paths, ArchiveFormat::Zip, 0)
                }
                ProgressTaskKind::QuickCinch { paths } => {
                    run_quick_pack(&paths, ArchiveFormat::Cinch, 5)
                }
            };
            std::process::exit(code);
        }
        LaunchMode::Gui { initial_path, .. } => {
            if let Some(p) = initial_path {
                let code = match dispatch_args(&["l".to_string(), p]) {
                    LaunchMode::CliDone(c) => c,
                    _ => 0,
                };
                std::process::exit(code);
            }
            let _ = dispatch_args(&["--help".to_string()]);
        }
    }
}
