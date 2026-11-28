use std::path::{Path, PathBuf};

use cinch_core::engine::{
    create_archive, delete_entries_in_archive, extract_archive, inspect_archive_info,
    list_archive, read_entry_bytes, rename_entry_in_archive, set_archive_comment, test_archive,
};
use cinch_core::explorer_shell::{install_shell_context_menu, uninstall_shell_context_menu};
use cinch_core::formats::format_from_extension;
use cinch_core::model::*;
use cinch_core::recovery::{lock_archive, protect_archive, repair_archive};
use cinch_core::sfx::{build_sfx_from_zip, strip_sfx_to_zip};
use cinch_core::tools::{convert_archives, find_files, generate_report, run_benchmark};

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum ProgressTaskKind {
    ExtractToFolder { archive: String },
    ExtractHere { archive: String },
    QuickZip { paths: Vec<String> },
    QuickCinch { paths: Vec<String> },
}

#[allow(dead_code)]
pub enum LaunchMode {
    Gui {
        initial_path: Option<String>,
        open_add_dialog_for: Vec<String>,
        open_extract_for: Option<String>,
        open_test_for: Option<String>,
    },
    ProgressTask(ProgressTaskKind),
    CliDone(i32),
}

pub fn dispatch_args(args: &[String]) -> LaunchMode {
    if args.is_empty() {
        return LaunchMode::Gui {
            initial_path: None,
            open_add_dialog_for: vec![],
            open_extract_for: None,
            open_test_for: None,
        };
    }

    let first = args[0].as_str();
    if first == "--add" {
        return LaunchMode::Gui {
            initial_path: args
                .get(1)
                .and_then(|p| Path::new(p).parent())
                .map(|p| p.to_string_lossy().to_string()),
            open_add_dialog_for: args[1..].to_vec(),
            open_extract_for: None,
            open_test_for: None,
        };
    }
    if first == "--extract" && args.len() >= 2 {
        return LaunchMode::Gui {
            initial_path: Some(args[1].clone()),
            open_add_dialog_for: vec![],
            open_extract_for: Some(args[1].clone()),
            open_test_for: None,
        };
    }
    if first == "--test-gui" && args.len() >= 2 {
        return LaunchMode::Gui {
            initial_path: Some(args[1].clone()),
            open_add_dialog_for: vec![],
            open_extract_for: None,
            open_test_for: Some(args[1].clone()),
        };
    }
    if first == "--extract-to-folder" && args.len() >= 2 {
        return LaunchMode::ProgressTask(ProgressTaskKind::ExtractToFolder {
            archive: args[1].clone(),
        });
    }
    if first == "--extract-here" && args.len() >= 2 {
        return LaunchMode::ProgressTask(ProgressTaskKind::ExtractHere {
            archive: args[1].clone(),
        });
    }
    if first == "--quick-zip" && args.len() >= 2 {
        return LaunchMode::ProgressTask(ProgressTaskKind::QuickZip {
            paths: args[1..].to_vec(),
        });
    }
    if first == "--quick-cinch" && args.len() >= 2 {
        return LaunchMode::ProgressTask(ProgressTaskKind::QuickCinch {
            paths: args[1..].to_vec(),
        });
    }

    // If first arg is an existing path (opened via Explorer double-click / Open With), open GUI to it
    if args.len() == 1 && !first.starts_with('-') && Path::new(first).exists() {
        return LaunchMode::Gui {
            initial_path: Some(first.to_string()),
            open_add_dialog_for: vec![],
            open_extract_for: None,
            open_test_for: None,
        };
    }

    let code = match first {
        "-h" | "--help" | "help" => {
            print_help();
            0
        }
        "-v" | "--version" | "version" => {
            println!("Cinch 1.0.0 — Fast, effortless Windows archive manager & CLI");
            0
        }
        "a" | "add" | "u" | "f" | "m" => run_add(first, &args[1..]),
        "x" | "e" | "extract" => run_extract(first == "e", &args[1..]),
        "l" | "lt" | "lb" | "list" => run_list(first, &args[1..]),
        "t" | "test" => run_test(&args[1..]),
        "d" | "delete" => run_delete(&args[1..]),
        "rn" | "rename" => run_rename(&args[1..]),
        "c" | "comment" => run_comment(&args[1..]),
        "k" | "lock" => run_lock(&args[1..]),
        "rr" | "protect" => run_protect(&args[1..]),
        "r" | "repair" => run_repair(&args[1..]),
        "s" | "s-" | "sfx" => run_sfx(first, &args[1..]),
        "cv" | "convert" => run_convert(&args[1..]),
        "p" | "print" => run_print(&args[1..]),
        "i" | "info" => run_info(&args[1..]),
        "find" => run_find(&args[1..]),
        "report" => run_report(&args[1..]),
        "bench" | "benchmark" => run_bench(&args[1..]),
        "shell-install" => run_shell_install(),
        "shell-uninstall" => run_shell_uninstall(),
        _ => {
            if Path::new(first).exists() {
                return LaunchMode::Gui {
                    initial_path: Some(first.to_string()),
                    open_add_dialog_for: vec![],
                    open_extract_for: None,
                    open_test_for: None,
                };
            }
            eprintln!("Unknown Cinch command: '{first}'. Run `cinch --help` for usage.");
            1
        }
    };
    LaunchMode::CliDone(code)
}

#[allow(dead_code)]
pub fn strip_archive_stem(p: &Path) -> String {
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("extracted");
    let lower = name.to_ascii_lowercase();
    for dbl in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
        if lower.ends_with(dbl) {
            return name[..name.len() - dbl.len()].to_string();
        }
    }
    p.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name)
        .to_string()
}

#[allow(dead_code)]
pub fn run_quick_extract(archive_str: &str, to_named_subfolder: bool) -> i32 {
    let arc_path = Path::new(archive_str);
    let parent = arc_path.parent().unwrap_or_else(|| Path::new("."));
    let dest = if to_named_subfolder {
        parent.join(strip_archive_stem(arc_path))
    } else {
        parent.to_path_buf()
    };
    let settings = cinch_core::settings::load_settings();
    let opts = ExtractOptions {
        archive_path: archive_str.to_string(),
        dest_dir: dest.to_string_lossy().to_string(),
        entries: vec![],
        password: if settings.default_password.is_empty() {
            None
        } else {
            Some(settings.default_password)
        },
        overwrite_mode: OverwriteMode::Overwrite,
        path_mode: PathMode::Relative,
        keep_broken: false,
        open_explorer_after: false,
        delete_archive_after: false,
        excluded_extensions: settings.prohibited_extensions,
    };
    match extract_archive(&opts) {
        Ok(res) => {
            cinch_core::settings::append_log(
                "info",
                "shell_extract",
                &format!("Extracted {} files to {}", res.files_extracted, res.dest_dir),
            );
            0
        }
        Err(e) => {
            cinch_core::settings::append_log("error", "shell_extract", &e);
            rfd::MessageDialog::new()
                .set_title("Cinch — Extraction Error")
                .set_description(&e)
                .set_level(rfd::MessageLevel::Error)
                .show();
            1
        }
    }
}

#[allow(dead_code)]
pub fn run_quick_pack(paths: &[String], fmt: ArchiveFormat, recovery_percent: u8) -> i32 {
    let first = Path::new(&paths[0]);
    let parent = first.parent().unwrap_or_else(|| Path::new("."));
    let stem = if paths.len() == 1 {
        if first.is_dir() {
            first
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("archive")
                .to_string()
        } else {
            first
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or("archive")
                .to_string()
        }
    } else {
        parent
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("archive")
            .to_string()
    };
    let out = parent.join(format!("{stem}.{}", fmt.extension()));
    let opts = CreateArchiveOptions {
        output_path: out.to_string_lossy().to_string(),
        source_paths: paths.to_vec(),
        base_dir: Some(parent.to_string_lossy().to_string()),
        format: fmt,
        compression_level: CompressionLevel::Normal,
        zip_method: ZipMethod::Deflate,
        password: None,
        encrypt_headers: false,
        solid: false,
        create_sfx: false,
        sfx_config: None,
        recovery_percent,
        lock_archive: false,
        test_after: false,
        delete_after: false,
        split_volume_bytes: None,
        comment: None,
        update_mode: UpdateMode::AddAndReplace,
        exclude_patterns: vec![],
        store_only_patterns: vec![],
        separate_archives: false,
    };
    match create_archive(&opts) {
        Ok(res) => {
            cinch_core::settings::append_log(
                "info",
                "shell_pack",
                &format!("Created {} ({} files)", res.output_paths.join(", "), res.files_added),
            );
            0
        }
        Err(e) => {
            cinch_core::settings::append_log("error", "shell_pack", &e);
            rfd::MessageDialog::new()
                .set_title("Cinch — Compression Error")
                .set_description(&e)
                .set_level(rfd::MessageLevel::Error)
                .show();
            1
        }
    }
}

fn print_help() {
    println!(
        r#"Cinch 1.0.0 — Archive Manager & CLI ("Tie it tight. Make it a cinch.")

USAGE:
  cinch                              Launch Cinch Desktop GUI
  cinch <archive_or_folder>          Open archive or folder in GUI
  cinch <command> [switches] <args>  Run CLI operation

COMMANDS (WinRAR/RAR-ergonomic verbs):
  a   <archive> <files...>           Add files/folders to archive
  u   <archive> <files...>           Update files in archive
  f   <archive> <files...>           Freshen existing files in archive
  m   <archive> <files...>           Move files to archive (delete after archiving)
  x   <archive> [dest] [entries...]  Extract with full relative paths
  e   <archive> [dest] [entries...]  Extract flat (without folder paths)
  l   <archive>                      List archive contents (lt = technical, lb = bare)
  t   <archive>                      Test archive integrity (CRC32 + recovery check)
  d   <archive> <entries...>         Delete entries from ZIP/CINCH archive
  rn  <archive> <old> <new>          Rename entry inside ZIP/CINCH archive
  c   <archive> [comment_text]       Show or set archive comment
  k   <archive>                      Lock archive against modification
  rr  <archive> [-rr<pct>]           Add Reed-Solomon recovery record (default 5%)
  r   <archive> [out_dir]            Repair damaged archive (RS or structural ZIP carver)
  s   <archive.zip> [out.exe]        Convert ZIP archive to standalone Windows SFX .exe
  s-  <archive.exe> [out.zip]        Strip SFX stub back into plain .zip
  cv  <archive> -fmt=<fmt> [dir]     Convert archive to another format
  p   <archive> <entry>              Print archived file content to stdout
  i   <archive>                      Show detailed archive info & BLAKE2b/SHA-256 digests
  find <dir_or_archive> <glob>       Search files & archives (-text=<q> | -hex=<bytes>)
  report <archive> [-fmt=html|txt|csv] [-o<file>]  Generate inventory report
  bench [-t<threads>]                Run multi-threaded compression benchmark
  shell-install / shell-uninstall    Add or remove Windows Explorer right-click menu

COMMON SWITCHES:
  -m0..-m5      Compression level (0=Store, 1=Fastest, 2=Fast, 3=Normal, 4=Good, 5=Best)
  -method=<m>   ZIP codec: store | deflate | bzip2 | lzma | xz
  -fmt=<fmt>    Target format: zip | cinch | 7z | tar | tar.gz | tar.bz2 | tar.xz | sfx
  -p<password>  Password for AES-256 encryption or decryption
  -he           Encrypt 7z headers (file names)
  -sfx          Create standalone Windows SFX executable
  -rr<pct>      Add Reed-Solomon recovery record (3..50%)
  -v<size>      Split into volumes (e.g. -v10m, -v500k, -v1048576)
  -k            Lock archive after creation
  -t            Test archive integrity right after creation
  -df           Delete source files after archiving
  -o+ / -o- / -or  Overwrite / Skip / Auto-rename on extraction
  -x<glob>      Exclude matching pattern (repeatable)
  -c<text>      Archive comment
"#
    );
}

fn parse_size_arg(s: &str) -> Option<u64> {
    let lower = s.trim().to_ascii_lowercase();
    if let Some(n) = lower.strip_suffix("gb").or_else(|| lower.strip_suffix('g')) {
        return n.parse::<u64>().ok().map(|v| v * 1024 * 1024 * 1024);
    }
    if let Some(n) = lower.strip_suffix("mb").or_else(|| lower.strip_suffix('m')) {
        return n.parse::<u64>().ok().map(|v| v * 1024 * 1024);
    }
    if let Some(n) = lower.strip_suffix("kb").or_else(|| lower.strip_suffix('k')) {
        return n.parse::<u64>().ok().map(|v| v * 1024);
    }
    lower.parse::<u64>().ok()
}

fn parse_format_str(s: &str) -> Option<ArchiveFormat> {
    match s.to_ascii_lowercase().as_str() {
        "zip" => Some(ArchiveFormat::Zip),
        "cinch" => Some(ArchiveFormat::Cinch),
        "7z" => Some(ArchiveFormat::SevenZ),
        "tar" => Some(ArchiveFormat::Tar),
        "tar.gz" | "tgz" => Some(ArchiveFormat::TarGz),
        "tar.bz2" | "tbz2" => Some(ArchiveFormat::TarBz2),
        "tar.xz" | "txz" => Some(ArchiveFormat::TarXz),
        "sfx" | "exe" => Some(ArchiveFormat::SfxZip),
        _ => None,
    }
}

fn run_add(verb: &str, args: &[String]) -> i32 {
    let mut level = CompressionLevel::Normal;
    let mut zip_method = ZipMethod::Deflate;
    let mut fmt_override: Option<ArchiveFormat> = None;
    let mut password: Option<String> = None;
    let mut encrypt_headers = false;
    let mut create_sfx = false;
    let mut recovery_percent: u8 = 0;
    let mut lock = false;
    let mut test_after = false;
    let mut delete_after = verb == "m";
    let mut split_bytes: Option<u64> = None;
    let mut comment: Option<String> = None;
    let mut excludes = Vec::new();
    let mut positional = Vec::new();

    for a in args {
        if let Some(m) = a.strip_prefix("-m") {
            match m {
                "0" => level = CompressionLevel::Store,
                "1" => level = CompressionLevel::Fastest,
                "2" => level = CompressionLevel::Fast,
                "3" => level = CompressionLevel::Normal,
                "4" => level = CompressionLevel::Good,
                "5" => level = CompressionLevel::Best,
                _ if m.starts_with("ethod=") => match &m[6..] {
                    "store" => zip_method = ZipMethod::Store,
                    "deflate" => zip_method = ZipMethod::Deflate,
                    "bzip2" => zip_method = ZipMethod::BZip2,
                    "lzma" => zip_method = ZipMethod::Lzma,
                    "xz" => zip_method = ZipMethod::Xz,
                    _ => {}
                },
                _ => {}
            }
        } else if let Some(f) = a.strip_prefix("-fmt=") {
            fmt_override = parse_format_str(f);
        } else if let Some(pw) = a.strip_prefix("-p") {
            password = Some(pw.to_string());
        } else if a == "-he" {
            encrypt_headers = true;
        } else if a == "-sfx" {
            create_sfx = true;
        } else if let Some(rr) = a.strip_prefix("-rr") {
            recovery_percent = rr.parse::<u8>().unwrap_or(5);
        } else if a == "-k" {
            lock = true;
        } else if a == "-t" {
            test_after = true;
        } else if a == "-df" {
            delete_after = true;
        } else if let Some(v) = a.strip_prefix("-v") {
            split_bytes = parse_size_arg(v);
        } else if let Some(c) = a.strip_prefix("-c") {
            comment = Some(c.to_string());
        } else if let Some(ex) = a.strip_prefix("-x") {
            excludes.push(ex.to_string());
        } else if !a.starts_with('-') {
            positional.push(a.clone());
        }
    }

    if positional.len() < 2 {
        eprintln!("Usage: cinch {verb} [switches] <archive> <files...>");
        return 1;
    }

    let output_path = positional[0].clone();
    let source_paths = positional[1..].to_vec();
    let mut format = fmt_override.unwrap_or_else(|| {
        let f = format_from_extension(Path::new(&output_path));
        if f == ArchiveFormat::Unknown {
            ArchiveFormat::Zip
        } else {
            f
        }
    });
    if create_sfx {
        format = ArchiveFormat::SfxZip;
    }

    let update_mode = match verb {
        "u" => UpdateMode::AddAndUpdate,
        "f" => UpdateMode::FreshenOnly,
        _ => UpdateMode::AddAndReplace,
    };

    let opts = CreateArchiveOptions {
        output_path,
        source_paths,
        base_dir: None,
        format,
        compression_level: level,
        zip_method,
        password,
        encrypt_headers,
        solid: format == ArchiveFormat::SevenZ,
        create_sfx,
        sfx_config: None,
        recovery_percent,
        lock_archive: lock,
        test_after,
        delete_after,
        split_volume_bytes: split_bytes,
        comment,
        update_mode,
        exclude_patterns: excludes,
        store_only_patterns: vec![],
        separate_archives: false,
    };

    match create_archive(&opts) {
        Ok(res) => {
            println!(
                "Created {} ({} file(s), {} -> {} bytes, {:.1}% ratio, {} ms)",
                res.output_paths.join(", "),
                res.files_added,
                res.total_input_bytes,
                res.output_bytes,
                res.ratio,
                res.elapsed_ms
            );
            if let Some(rec) = res.recovery_path {
                println!("Recovery record: {rec}");
            }
            if let Some(ok) = res.tested_ok {
                println!("Post-archive test: {}", if ok { "OK" } else { "FAILED" });
            }
            for w in res.warnings {
                eprintln!("Warning: {w}");
            }
            0
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn run_extract(flat: bool, args: &[String]) -> i32 {
    let mut overwrite_mode = OverwriteMode::Overwrite;
    let mut password: Option<String> = None;
    let mut keep_broken = false;
    let mut positional = Vec::new();

    for a in args {
        if a == "-o+" || a == "-y" {
            overwrite_mode = OverwriteMode::Overwrite;
        } else if a == "-o-" {
            overwrite_mode = OverwriteMode::Skip;
        } else if a == "-or" {
            overwrite_mode = OverwriteMode::AutoRename;
        } else if a == "-kb" {
            keep_broken = true;
        } else if let Some(pw) = a.strip_prefix("-p") {
            password = Some(pw.to_string());
        } else if !a.starts_with('-') {
            positional.push(a.clone());
        }
    }

    if positional.is_empty() {
        eprintln!("Usage: cinch {} [switches] <archive> [dest_dir] [entries...]", if flat { "e" } else { "x" });
        return 1;
    }

    let archive_path = positional[0].clone();
    let dest_dir = positional
        .get(1)
        .cloned()
        .unwrap_or_else(|| ".".to_string());
    let entries = if positional.len() > 2 {
        positional[2..].to_vec()
    } else {
        vec![]
    };

    let opts = ExtractOptions {
        archive_path,
        dest_dir,
        entries,
        password,
        overwrite_mode,
        path_mode: if flat {
            PathMode::Flat
        } else {
            PathMode::Relative
        },
        keep_broken,
        open_explorer_after: false,
        delete_archive_after: false,
        excluded_extensions: vec![],
    };

    match extract_archive(&opts) {
        Ok(res) => {
            println!(
                "Extracted {} file(s), {} folder(s) ({} bytes) to {} in {} ms",
                res.files_extracted, res.folders_created, res.bytes_written, res.dest_dir, res.elapsed_ms
            );
            for w in res.warnings {
                eprintln!("Warning: {w}");
            }
            0
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn run_list(verb: &str, args: &[String]) -> i32 {
    let mut password: Option<String> = None;
    let mut target: Option<String> = None;
    for a in args {
        if let Some(pw) = a.strip_prefix("-p") {
            password = Some(pw.to_string());
        } else if !a.starts_with('-') {
            target = Some(a.clone());
        }
    }
    let Some(path) = target else {
        eprintln!("Usage: cinch {verb} [-p<password>] <archive>");
        return 1;
    };

    match list_archive(Path::new(&path), password.as_deref(), true, "") {
        Ok(listing) => {
            if verb == "lb" {
                for e in &listing.entries {
                    println!("{}", e.path);
                }
                return 0;
            }
            println!(
                "Archive: {} [{}] ({} files, {} folders, {} -> {} bytes, {:.1}%)",
                listing.archive_path,
                listing.format_label,
                listing.total_files,
                listing.total_folders,
                listing.total_size,
                listing.packed_size,
                listing.ratio
            );
            if !listing.comment.is_empty() {
                println!("Comment: {}", listing.comment);
            }
            println!(
                "{:>12} {:>12} {:>6} {:>10}  {}",
                "Size", "Packed", "Ratio", "CRC32", "Name"
            );
            println!("{}", "-".repeat(76));
            for e in &listing.entries {
                let enc = if e.encrypted { "*" } else { " " };
                println!(
                    "{:>12} {:>12} {:>5.0}% {:>10} {}{}",
                    e.size,
                    e.packed_size,
                    e.ratio,
                    e.crc32.as_deref().unwrap_or("-"),
                    enc,
                    e.path
                );
            }
            0
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn run_test(args: &[String]) -> i32 {
    let mut password: Option<String> = None;
    let mut target: Option<String> = None;
    for a in args {
        if let Some(pw) = a.strip_prefix("-p") {
            password = Some(pw.to_string());
        } else if !a.starts_with('-') {
            target = Some(a.clone());
        }
    }
    let Some(path) = target else {
        eprintln!("Usage: cinch t [-p<password>] <archive>");
        return 1;
    };
    match test_archive(Path::new(&path), password.as_deref()) {
        Ok(res) => {
            println!(
                "Tested {} [{}]: {}/{} OK, {} error(s) in {} ms",
                res.archive_path,
                res.format_label,
                res.ok_count,
                res.total_checked,
                res.error_count,
                res.elapsed_ms
            );
            if let Some(rv) = res.recovery_verified {
                println!("Recovery record: {}", if rv { "VERIFIED" } else { "CORRUPT" });
            }
            for err in &res.errors {
                eprintln!("  FAIL {}: {}", err.entry, err.message);
            }
            if res.error_count == 0 { 0 } else { 2 }
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn run_delete(args: &[String]) -> i32 {
    if args.len() < 2 {
        eprintln!("Usage: cinch d <archive> <entries...>");
        return 1;
    }
    match delete_entries_in_archive(Path::new(&args[0]), &args[1..]) {
        Ok(n) => {
            println!("Deleted {n} entry(s) from {}", args[0]);
            0
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn run_rename(args: &[String]) -> i32 {
    if args.len() < 3 {
        eprintln!("Usage: cinch rn <archive> <old_name> <new_name>");
        return 1;
    }
    match rename_entry_in_archive(Path::new(&args[0]), &args[1], &args[2]) {
        Ok(()) => {
            println!("Renamed '{}' -> '{}' in {}", args[1], args[2], args[0]);
            0
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn run_comment(args: &[String]) -> i32 {
    if args.is_empty() {
        eprintln!("Usage: cinch c <archive> [new_comment]");
        return 1;
    }
    if args.len() == 1 {
        match inspect_archive_info(Path::new(&args[0]), None) {
            Ok(info) => {
                if info.comment.is_empty() {
                    println!("(No archive comment)");
                } else {
                    println!("{}", info.comment);
                }
                0
            }
            Err(e) => {
                eprintln!("Error: {e}");
                1
            }
        }
    } else {
        let text = args[1..].join(" ");
        match set_archive_comment(Path::new(&args[0]), &text) {
            Ok(()) => {
                println!("Updated comment on {}", args[0]);
                0
            }
            Err(e) => {
                eprintln!("Error: {e}");
                1
            }
        }
    }
}

fn run_lock(args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        eprintln!("Usage: cinch k <archive>");
        return 1;
    };
    match lock_archive(Path::new(path)) {
        Ok(()) => {
            println!("Locked archive: {path}");
            0
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn run_protect(args: &[String]) -> i32 {
    let mut pct: u8 = 5;
    let mut target: Option<String> = None;
    for a in args {
        if let Some(v) = a.strip_prefix("-rr") {
            pct = v.parse::<u8>().unwrap_or(5);
        } else if !a.starts_with('-') {
            target = Some(a.clone());
        }
    }
    let Some(path) = target else {
        eprintln!("Usage: cinch rr <archive> [-rr<percent>]");
        return 1;
    };
    match protect_archive(Path::new(&path), pct) {
        Ok(res) => {
            println!(
                "Protected {} with {}% Reed-Solomon recovery ({} data / {} parity shards -> {}, {} bytes)",
                res.archive_path,
                res.recovery_percent,
                res.data_shards,
                res.parity_shards,
                res.recovery_location,
                res.recovery_bytes
            );
            0
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn run_repair(args: &[String]) -> i32 {
    let Some(src) = args.first() else {
        eprintln!("Usage: cinch r <archive> [output_dir]");
        return 1;
    };
    let out_dir = args
        .get(1)
        .map(PathBuf::from)
        .or_else(|| Path::new(src).parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    match repair_archive(Path::new(src), &out_dir) {
        Ok(res) => {
            println!("Repaired -> {} via {}", res.repaired_path, res.method);
            for n in res.notes {
                println!("  {n}");
            }
            0
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn run_sfx(verb: &str, args: &[String]) -> i32 {
    let Some(src) = args.first() else {
        eprintln!("Usage: cinch s <archive.zip> [out.exe]  OR  cinch s- <archive.exe> [out.zip]");
        return 1;
    };
    if verb == "s-" {
        let out = args
            .get(1)
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(src).with_extension("zip"));
        match strip_sfx_to_zip(Path::new(src), &out) {
            Ok(bytes) => {
                println!("Stripped SFX -> {} ({bytes} bytes)", out.display());
                0
            }
            Err(e) => {
                eprintln!("Error: {e}");
                1
            }
        }
    } else {
        let out = args
            .get(1)
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(src).with_extension("exe"));
        match build_sfx_from_zip(Path::new(src), &out, &SfxConfig::default()) {
            Ok((stub_sz, total)) => {
                println!(
                    "Created SFX executable: {} (stub {} B, total {} B)",
                    out.display(),
                    stub_sz,
                    total
                );
                0
            }
            Err(e) => {
                eprintln!("Error: {e}");
                1
            }
        }
    }
}

fn run_convert(args: &[String]) -> i32 {
    let mut fmt = ArchiveFormat::Zip;
    let mut positional = Vec::new();
    for a in args {
        if let Some(f) = a.strip_prefix("-fmt=") {
            if let Some(parsed) = parse_format_str(f) {
                fmt = parsed;
            }
        } else if !a.starts_with('-') {
            positional.push(a.clone());
        }
    }
    if positional.is_empty() {
        eprintln!("Usage: cinch cv <archive> -fmt=<zip|cinch|7z|tar.gz|tar.bz2|tar.xz|sfx> [dest_dir]");
        return 1;
    }
    let opts = ConvertOptions {
        archive_paths: vec![positional[0].clone()],
        target_format: fmt,
        dest_dir: positional.get(1).cloned(),
        compression_level: CompressionLevel::Normal,
        zip_method: ZipMethod::Deflate,
        password: None,
        delete_originals: false,
        skip_encrypted: false,
        lowest_allowed_ratio: None,
    };
    match convert_archives(&opts) {
        Ok(res) => {
            for item in &res.items {
                println!(
                    "{} -> {:?} [{}] ({} -> {} bytes)",
                    item.source_path,
                    item.output_path,
                    item.status,
                    item.original_bytes,
                    item.converted_bytes
                );
            }
            if res.failed == 0 { 0 } else { 1 }
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn run_print(args: &[String]) -> i32 {
    if args.len() < 2 {
        eprintln!("Usage: cinch p <archive> <entry>");
        return 1;
    }
    match read_entry_bytes(Path::new(&args[0]), &args[1], None, 10 * 1024 * 1024) {
        Ok((bytes, _, _)) => {
            use std::io::Write;
            let _ = std::io::stdout().write_all(&bytes);
            0
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn run_info(args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        eprintln!("Usage: cinch i <archive>");
        return 1;
    };
    match inspect_archive_info(Path::new(path), None) {
        Ok(info) => {
            println!("Archive:          {}", info.path);
            println!("Format:           {} ({})", info.format_label, info.version_to_extract);
            println!("Files / Folders:  {} / {}", info.total_files, info.total_folders);
            println!("Total / Packed:   {} / {} bytes ({:.1}%)", info.total_size, info.packed_size, info.ratio);
            println!("Encrypted:        {} ({})", info.encrypted, info.encryption_type);
            println!("Solid / Locked:   {} / {}", info.solid, info.locked);
            println!("Recovery Record:  {} ({}%)", info.has_recovery_record, info.recovery_percent);
            println!("Volume:           {}", info.volume_info);
            println!("BLAKE2b (128b):   {}", info.blake2_digest);
            println!("SHA-256:          {}", info.sha256_digest);
            if !info.comment.is_empty() {
                println!("Comment:\n{}", info.comment);
            }
            0
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn run_find(args: &[String]) -> i32 {
    let mut text_query = String::new();
    let mut hex_search = false;
    let mut positional = Vec::new();
    for a in args {
        if let Some(t) = a.strip_prefix("-text=") {
            text_query = t.to_string();
        } else if let Some(h) = a.strip_prefix("-hex=") {
            text_query = h.to_string();
            hex_search = true;
        } else if !a.starts_with('-') {
            positional.push(a.clone());
        }
    }
    if positional.len() < 2 {
        eprintln!("Usage: cinch find <dir_or_archive> <glob> [-text=<q> | -hex=<hex>]");
        return 1;
    }
    let opts = FindOptions {
        search_area: positional[0].clone(),
        name_pattern: positional[1].clone(),
        text_query,
        match_case: false,
        hex_search,
        search_subfolders: true,
        search_files: true,
        search_archives: true,
        skip_encrypted: false,
        max_results: 500,
    };
    match find_files(&opts) {
        Ok(matches) => {
            for m in &matches {
                let tag = if m.in_archive { "[ARC]" } else { "[FS] " };
                println!("{tag} {} :: {} ({} B)", m.container_path, m.entry_path, m.size);
            }
            println!("Found {} match(es).", matches.len());
            0
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn run_report(args: &[String]) -> i32 {
    let mut format = "txt".to_string();
    let mut out_path = None;
    let mut src = None;
    for a in args {
        if let Some(f) = a.strip_prefix("-fmt=") {
            format = f.to_string();
        } else if let Some(o) = a.strip_prefix("-o") {
            out_path = Some(o.to_string());
        } else if !a.starts_with('-') {
            src = Some(a.clone());
        }
    }
    let Some(source_path) = src else {
        eprintln!("Usage: cinch report <archive_or_dir> [-fmt=html|txt|csv] [-o<path>]");
        return 1;
    };
    let opts = ReportOptions {
        source_path,
        output_path: out_path,
        format,
        include_size: true,
        include_packed: true,
        include_date: true,
        include_checksum: true,
        include_headers: true,
        sort_by: "name".into(),
    };
    match generate_report(&opts, None) {
        Ok(r) => {
            if let Some(p) = r.saved_path {
                println!("Report saved to {p} ({} entries)", r.entry_count);
            } else {
                println!("{}", r.content);
            }
            0
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn run_bench(args: &[String]) -> i32 {
    let mut threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    for a in args {
        if let Some(t) = a.strip_prefix("-t") {
            if let Ok(n) = t.parse::<usize>() {
                threads = n;
            }
        }
    }
    let r = run_benchmark(threads, 4);
    println!(
        "Cinch Benchmark ({} / {} logical cores): {:.0} KB/s (1-thread: {:.0} KB/s) | {:.1} MB in {} ms | Errors: {}",
        r.threads,
        r.cpu_logical_cores,
        r.speed_kbps,
        r.single_thread_kbps,
        r.processed_mb,
        r.elapsed_ms,
        r.errors_found
    );
    0
}

fn run_shell_install() -> i32 {
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("cinch.exe")))
        .filter(|p| p.exists())
        .or_else(|| std::env::current_exe().ok())
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "cinch.exe".into());
    match install_shell_context_menu(&exe) {
        Ok(msg) => {
            println!("{msg}");
            0
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn run_shell_uninstall() -> i32 {
    match uninstall_shell_context_menu() {
        Ok(msg) => {
            println!("{msg}");
            0
        }
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}
