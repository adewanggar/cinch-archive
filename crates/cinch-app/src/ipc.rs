use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use cinch_core::engine::{
    create_archive_with_progress, delete_entries_in_archive, extract_archive_with_progress,
    inspect_archive_info, list_archive, list_disk_dir, list_drives, list_folder_children,
    rename_entry_in_archive, set_archive_comment, test_archive_with_progress,
};
use cinch_core::explorer_shell::{install_shell_context_menu, uninstall_shell_context_menu};
use cinch_core::formats::is_known_archive_extension;
use cinch_core::model::*;
use cinch_core::recovery::{lock_archive, protect_archive, repair_archive};
use cinch_core::settings::{
    append_log, clear_log, export_settings, import_settings, load_favorites, load_log,
    load_passwords, load_profiles, load_settings, push_recent_archive, save_favorites,
    save_passwords, save_profiles, save_settings,
};
use cinch_core::sfx::{build_sfx_from_zip, strip_sfx_to_zip};
use cinch_core::tools::{convert_archives, find_files, generate_report, run_benchmark, view_file};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Deserialize)]
pub struct IpcRequest {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize)]
pub struct IpcResponse {
    pub id: u64,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub type ActiveOpsMap = Arc<Mutex<HashMap<String, ProgressControl>>>;

pub fn handle_request_with_progress<F: FnMut(ProgressEvent)>(
    req: IpcRequest,
    active_ops: &ActiveOpsMap,
    on_progress: &mut F,
) -> IpcResponse {
    let op_id = req
        .params
        .get("op_id")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| req.id.to_string());

    match dispatch(&req.method, req.params, &op_id, active_ops, on_progress) {
        Ok(val) => IpcResponse {
            id: req.id,
            ok: true,
            data: Some(val),
            error: None,
        },
        Err(msg) => {
            append_log("error", &req.method, &msg);
            IpcResponse {
                id: req.id,
                ok: false,
                data: None,
                error: Some(msg),
            }
        }
    }
}

fn dispatch<F: FnMut(ProgressEvent)>(
    method: &str,
    params: Value,
    op_id: &str,
    active_ops: &ActiveOpsMap,
    on_progress: &mut F,
) -> Result<Value, String> {
    match method {
        "bootstrap" => {
            let settings = load_settings();
            let profiles = load_profiles();
            let favorites = load_favorites();
            let passwords = load_passwords();
            let drives = list_drives();
            let home_dir = dirs::home_dir()
                .or_else(dirs::desktop_dir)
                .unwrap_or_else(|| PathBuf::from("C:\\"))
                .to_string_lossy()
                .to_string();
            let logical_cores = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4);
            let sfx_ready = cinch_core::sfx::locate_sfx_stub().is_some();
            let unrar_ready = cinch_core::rar_parser::find_unrar_binary().is_some();
            Ok(json!({
                "version": "1.0.0",
                "settings": settings,
                "profiles": profiles,
                "favorites": favorites,
                "passwords": passwords,
                "drives": drives,
                "home_dir": home_dir,
                "logical_cores": logical_cores,
                "sfx_ready": sfx_ready,
                "unrar_ready": unrar_ready
            }))
        }
        "list_drives" => Ok(serde_json::to_value(list_drives()).unwrap()),
        "list_folder_children" => {
            let path = params["path"].as_str().ok_or("Missing path")?;
            Ok(serde_json::to_value(list_folder_children(Path::new(path))).unwrap())
        }
        "list_disk" => {
            let path = params["path"].as_str().ok_or("Missing path")?;
            let archives_first = params["show_archives_first"].as_bool().unwrap_or(true);
            let listing = list_disk_dir(Path::new(path), archives_first)?;
            Ok(serde_json::to_value(listing).unwrap())
        }
        "list_archive" => {
            let path = params["path"].as_str().ok_or("Missing archive path")?;
            let password = params["password"].as_str();
            let flat = params["flat_view"].as_bool().unwrap_or(false);
            let subpath = params["subpath"].as_str().unwrap_or("");
            let listing = list_archive(Path::new(path), password, flat, subpath)?;
            push_recent_archive(path);
            Ok(serde_json::to_value(listing).unwrap())
        }
        "archive_info" => {
            let path = params["path"].as_str().ok_or("Missing archive path")?;
            let password = params["password"].as_str();
            let info = inspect_archive_info(Path::new(path), password)?;
            Ok(serde_json::to_value(info).unwrap())
        }
        "create_archive" => {
            let opts: CreateArchiveOptions =
                serde_json::from_value(params).map_err(|e| format!("Invalid options: {e}"))?;
            let ctrl = ProgressControl::new();
            if let Ok(mut map) = active_ops.lock() {
                map.insert(op_id.to_string(), ctrl.clone());
            }
            let res = create_archive_with_progress(&opts, op_id.to_string(), ctrl, on_progress);
            if let Ok(mut map) = active_ops.lock() {
                map.remove(op_id);
            }
            let res = res?;
            append_log(
                "info",
                "create_archive",
                &format!(
                    "Created {} ({} files, {:.1}% ratio)",
                    res.output_paths.join(", "),
                    res.files_added,
                    res.ratio
                ),
            );
            Ok(serde_json::to_value(res).unwrap())
        }
        "extract_archive" => {
            let opts: ExtractOptions =
                serde_json::from_value(params).map_err(|e| format!("Invalid options: {e}"))?;
            let ctrl = ProgressControl::new();
            if let Ok(mut map) = active_ops.lock() {
                map.insert(op_id.to_string(), ctrl.clone());
            }
            let res = extract_archive_with_progress(&opts, op_id.to_string(), ctrl, on_progress);
            if let Ok(mut map) = active_ops.lock() {
                map.remove(op_id);
            }
            let res = res?;
            append_log(
                "info",
                "extract_archive",
                &format!(
                    "Extracted {} files to {} ({} ms)",
                    res.files_extracted, res.dest_dir, res.elapsed_ms
                ),
            );
            Ok(serde_json::to_value(res).unwrap())
        }
        "test_archive" => {
            let path = params["path"].as_str().ok_or("Missing archive path")?;
            let password = params["password"].as_str();
            let ctrl = ProgressControl::new();
            if let Ok(mut map) = active_ops.lock() {
                map.insert(op_id.to_string(), ctrl.clone());
            }
            let res = test_archive_with_progress(
                Path::new(path),
                password,
                op_id.to_string(),
                ctrl,
                on_progress,
            );
            if let Ok(mut map) = active_ops.lock() {
                map.remove(op_id);
            }
            let res = res?;
            append_log(
                if res.error_count == 0 { "info" } else { "warn" },
                "test_archive",
                &format!(
                    "Tested {}: {}/{} OK, {} errors",
                    path, res.ok_count, res.total_checked, res.error_count
                ),
            );
            Ok(serde_json::to_value(res).unwrap())
        }
        "pause_op" => {
            let target_id = params["op_id"].as_str().unwrap_or("");
            let paused = params["paused"].as_bool().unwrap_or(true);
            if let Ok(map) = active_ops.lock() {
                if let Some(ctrl) = map.get(target_id) {
                    ctrl.set_paused(paused);
                }
            }
            Ok(json!({ "ok": true }))
        }
        "cancel_op" => {
            let target_id = params["op_id"].as_str().unwrap_or("");
            if let Ok(map) = active_ops.lock() {
                if let Some(ctrl) = map.get(target_id) {
                    ctrl.cancel();
                }
            }
            Ok(json!({ "ok": true }))
        }
        "delete_entries" => {
            let archive_path = params["archive_path"].as_str();
            let targets: Vec<String> = serde_json::from_value(params["targets"].clone())
                .map_err(|e| format!("Invalid targets: {e}"))?;
            if let Some(arc) = archive_path.filter(|s| !s.is_empty()) {
                let n = delete_entries_in_archive(Path::new(arc), &targets)?;
                append_log("info", "delete_entries", &format!("Removed {n} entries from {arc}"));
                Ok(json!({ "removed": n }))
            } else {
                let mut removed = 0usize;
                for t in &targets {
                    let p = Path::new(t);
                    if p.is_dir() {
                        fs::remove_dir_all(p).map_err(|e| format!("Delete failed ({t}): {e}"))?;
                        removed += 1;
                    } else if p.is_file() {
                        fs::remove_file(p).map_err(|e| format!("Delete failed ({t}): {e}"))?;
                        removed += 1;
                    }
                }
                append_log("info", "delete_disk", &format!("Deleted {removed} disk item(s)"));
                Ok(json!({ "removed": removed }))
            }
        }
        "rename_entry" => {
            let archive_path = params["archive_path"].as_str();
            let old_name = params["old_name"].as_str().ok_or("Missing old_name")?;
            let new_name = params["new_name"].as_str().ok_or("Missing new_name")?;
            if let Some(arc) = archive_path.filter(|s| !s.is_empty()) {
                rename_entry_in_archive(Path::new(arc), old_name, new_name)?;
                append_log("info", "rename_entry", &format!("Renamed {old_name} -> {new_name}"));
                Ok(json!({ "renamed": true }))
            } else {
                let src = Path::new(old_name);
                let dst = src
                    .parent()
                    .map(|p| p.join(new_name))
                    .unwrap_or_else(|| PathBuf::from(new_name));
                fs::rename(src, &dst).map_err(|e| format!("Rename failed: {e}"))?;
                append_log("info", "rename_disk", &format!("Renamed {old_name} -> {}", dst.display()));
                Ok(json!({ "renamed": true, "new_path": dst.to_string_lossy() }))
            }
        }
        "set_comment" => {
            let path = params["path"].as_str().ok_or("Missing path")?;
            let comment = params["comment"].as_str().unwrap_or("");
            set_archive_comment(Path::new(path), comment)?;
            append_log("info", "set_comment", &format!("Updated comment on {path}"));
            Ok(json!({ "ok": true }))
        }
        "lock_archive" => {
            let path = params["path"].as_str().ok_or("Missing path")?;
            lock_archive(Path::new(path))?;
            append_log("info", "lock_archive", &format!("Locked {path}"));
            Ok(json!({ "locked": true }))
        }
        "protect_archive" => {
            let path = params["path"].as_str().ok_or("Missing path")?;
            let percent = params["percent"].as_u64().unwrap_or(5) as u8;
            let res = protect_archive(Path::new(path), percent)?;
            append_log(
                "info",
                "protect_archive",
                &format!(
                    "Added {}% Reed-Solomon recovery ({} data / {} parity shards) to {}",
                    res.recovery_percent, res.data_shards, res.parity_shards, path
                ),
            );
            Ok(serde_json::to_value(res).unwrap())
        }
        "repair_archive" => {
            let path = params["path"].as_str().ok_or("Missing path")?;
            let out_dir = params["output_dir"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .or_else(|| Path::new(path).parent().map(|p| p.to_path_buf()))
                .unwrap_or_else(|| PathBuf::from("."));
            let res = repair_archive(Path::new(path), &out_dir)?;
            append_log(
                "info",
                "repair_archive",
                &format!("Repaired {} -> {} ({})", path, res.repaired_path, res.method),
            );
            Ok(serde_json::to_value(res).unwrap())
        }
        "convert_to_sfx" => {
            let src = params["path"].as_str().ok_or("Missing archive path")?;
            let out = params["output_path"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| Path::new(src).with_extension("exe"));
            let cfg: SfxConfig = serde_json::from_value(params["config"].clone()).unwrap_or_default();
            let (stub_sz, total) = build_sfx_from_zip(Path::new(src), &out, &cfg)?;
            append_log(
                "info",
                "convert_to_sfx",
                &format!("Built SFX {} ({total} bytes)", out.display()),
            );
            Ok(json!({
                "output_path": out.to_string_lossy(),
                "stub_size": stub_sz,
                "total_size": total
            }))
        }
        "strip_sfx" => {
            let src = params["path"].as_str().ok_or("Missing SFX path")?;
            let out = params["output_path"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| Path::new(src).with_extension("zip"));
            let bytes = strip_sfx_to_zip(Path::new(src), &out)?;
            append_log("info", "strip_sfx", &format!("Stripped SFX -> {}", out.display()));
            Ok(json!({ "output_path": out.to_string_lossy(), "bytes": bytes }))
        }
        "convert_archives" => {
            let opts: ConvertOptions =
                serde_json::from_value(params).map_err(|e| format!("Invalid convert options: {e}"))?;
            let res = convert_archives(&opts)?;
            append_log(
                "info",
                "convert_archives",
                &format!(
                    "Converted {} archive(s), {} skipped, {} failed",
                    res.succeeded, res.skipped, res.failed
                ),
            );
            Ok(serde_json::to_value(res).unwrap())
        }
        "find_files" => {
            let opts: FindOptions =
                serde_json::from_value(params).map_err(|e| format!("Invalid find options: {e}"))?;
            let matches = find_files(&opts)?;
            Ok(serde_json::to_value(matches).unwrap())
        }
        "generate_report" => {
            let opts: ReportOptions =
                serde_json::from_value(params["options"].clone()).map_err(|e| e.to_string())?;
            let password = params["password"].as_str();
            let res = generate_report(&opts, password)?;
            append_log(
                "info",
                "generate_report",
                &format!("Generated {} report ({} entries)", opts.format, res.entry_count),
            );
            Ok(serde_json::to_value(res).unwrap())
        }
        "run_benchmark" => {
            let threads = params["threads"].as_u64().unwrap_or(4) as usize;
            let iterations = params["iterations"].as_u64().unwrap_or(4) as usize;
            let res = run_benchmark(threads, iterations);
            append_log(
                "info",
                "benchmark",
                &format!(
                    "Benchmark ({}T): {:.0} KB/s, {:.1} MB, {} errors",
                    res.threads, res.speed_kbps, res.processed_mb, res.errors_found
                ),
            );
            Ok(serde_json::to_value(res).unwrap())
        }
        "view_file" => {
            let archive_path = params["archive_path"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let entry_path = params["entry_path"].as_str().ok_or("Missing entry_path")?;
            let password = params["password"].as_str();
            let encoding = params["encoding"].as_str().unwrap_or("auto");
            let content = view_file(archive_path.as_deref(), entry_path, password, encoding)?;
            Ok(serde_json::to_value(content).unwrap())
        }
        "create_folder" => {
            let parent = params["parent"].as_str().ok_or("Missing parent")?;
            let name = params["name"].as_str().ok_or("Missing name")?;
            let target = Path::new(parent).join(name);
            fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            Ok(json!({ "path": target.to_string_lossy() }))
        }
        "save_archive_copy" => {
            let src = params["src"].as_str().ok_or("Missing src")?;
            let dest = params["dest"].as_str().ok_or("Missing dest")?;
            fs::copy(src, dest).map_err(|e| format!("Failed copying archive: {e}"))?;
            append_log("info", "save_archive_copy", &format!("Saved copy to {dest}"));
            Ok(json!({ "dest": dest }))
        }
        "open_in_explorer" => {
            let path = params["path"].as_str().ok_or("Missing path")?;
            let p = Path::new(path);
            let mut cmd = std::process::Command::new("explorer.exe");
            if p.is_file() {
                cmd.arg(format!("/select,{path}"));
            } else {
                cmd.arg(path);
            }
            let _ = cmd.spawn();
            Ok(json!({ "ok": true }))
        }
        "is_archive_path" => {
            let path = params["path"].as_str().unwrap_or("");
            let p = Path::new(path);
            Ok(json!({ "is_archive": p.is_file() && is_known_archive_extension(p) }))
        }
        // Settings, Profiles, Favorites, Passwords, Log
        "save_settings" => {
            let s: AppSettings = serde_json::from_value(params).map_err(|e| e.to_string())?;
            save_settings(&s)?;
            Ok(json!({ "saved": true }))
        }
        "export_settings" => {
            let dest = rfd::FileDialog::new()
                .set_title("Export Cinch Settings")
                .set_file_name("cinch-settings.json")
                .add_filter("JSON", &["json"])
                .save_file();
            if let Some(p) = dest {
                export_settings(&p)?;
                Ok(json!({ "path": p.to_string_lossy() }))
            } else {
                Ok(json!({ "cancelled": true }))
            }
        }
        "import_settings" => {
            let src = rfd::FileDialog::new()
                .set_title("Import Cinch Settings")
                .add_filter("JSON", &["json"])
                .pick_file();
            if let Some(p) = src {
                let s = import_settings(&p)?;
                Ok(json!({ "settings": s }))
            } else {
                Ok(json!({ "cancelled": true }))
            }
        }
        "save_profiles" => {
            let profiles: Vec<CompressionProfile> =
                serde_json::from_value(params).map_err(|e| e.to_string())?;
            save_profiles(&profiles)?;
            Ok(json!({ "saved": true }))
        }
        "save_favorites" => {
            let favs: Vec<FavoriteEntry> =
                serde_json::from_value(params).map_err(|e| e.to_string())?;
            save_favorites(&favs)?;
            Ok(json!({ "saved": true }))
        }
        "save_passwords" => {
            let pwds: Vec<PasswordPreset> =
                serde_json::from_value(params).map_err(|e| e.to_string())?;
            save_passwords(&pwds)?;
            Ok(json!({ "saved": true }))
        }
        "get_log" => Ok(serde_json::to_value(load_log()).unwrap()),
        "clear_log" => {
            clear_log()?;
            Ok(json!({ "cleared": true }))
        }
        "shell_install" => {
            let exe = std::env::current_exe()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| "cinch.exe".into());
            let msg = install_shell_context_menu(&exe)?;
            let mut s = load_settings();
            s.shell_integrated = true;
            let _ = save_settings(&s);
            append_log("info", "shell_install", &msg);
            Ok(json!({ "message": msg }))
        }
        "shell_uninstall" => {
            let msg = uninstall_shell_context_menu()?;
            let mut s = load_settings();
            s.shell_integrated = false;
            let _ = save_settings(&s);
            append_log("info", "shell_uninstall", &msg);
            Ok(json!({ "message": msg }))
        }
        // Native OS File & Folder Dialogs
        "pick_open_archive" => {
            let picked = rfd::FileDialog::new()
                .set_title("Open Archive")
                .add_filter(
                    "All Supported Archives",
                    &[
                        "zip", "cinch", "7z", "rar", "tar", "gz", "tgz", "bz2", "tbz2", "xz",
                        "txz", "zst", "cab", "iso", "exe", "jar", "apk", "msix", "001",
                    ],
                )
                .add_filter("All Files", &["*"])
                .pick_file();
            Ok(json!({ "path": picked.map(|p| p.to_string_lossy().to_string()) }))
        }
        "pick_files" => {
            let mut dlg = rfd::FileDialog::new().set_title("Select Files");
            if let Some(dir) = params["dir"].as_str().filter(|s| !s.is_empty()) {
                dlg = dlg.set_directory(dir);
            }
            let picked = dlg.pick_files().unwrap_or_default();
            let list: Vec<String> = picked
                .into_iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect();
            Ok(json!({ "paths": list }))
        }
        "pick_folder" => {
            let mut dlg = rfd::FileDialog::new().set_title(
                params["title"]
                    .as_str()
                    .unwrap_or("Select Destination Folder"),
            );
            if let Some(dir) = params["dir"].as_str().filter(|s| !s.is_empty()) {
                dlg = dlg.set_directory(dir);
            }
            let picked = dlg.pick_folder();
            Ok(json!({ "path": picked.map(|p| p.to_string_lossy().to_string()) }))
        }
        "pick_save_file" => {
            let mut dlg = rfd::FileDialog::new()
                .set_title(params["title"].as_str().unwrap_or("Save File"));
            if let Some(dir) = params["dir"].as_str().filter(|s| !s.is_empty()) {
                dlg = dlg.set_directory(dir);
            }
            if let Some(name) = params["default_name"].as_str().filter(|s| !s.is_empty()) {
                dlg = dlg.set_file_name(name);
            }
            let picked = dlg.save_file();
            Ok(json!({ "path": picked.map(|p| p.to_string_lossy().to_string()) }))
        }
        other => Err(format!("Unknown IPC method: {other}")),
    }
}
