#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cli;
mod ipc;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;

use base64::Engine as _;
use cinch_core::engine::{create_archive_with_progress, extract_archive_with_progress};
use cinch_core::model::*;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::http::Response;
use wry::{DragDropEvent, WebViewBuilder};

use crate::cli::{LaunchMode, ProgressTaskKind, dispatch_args, strip_archive_stem};
use crate::ipc::{ActiveOpsMap, IpcRequest, IpcResponse, handle_request_with_progress};

const INDEX_HTML: &str = include_str!("../ui/index.html");
const PROGRESS_HTML: &str = include_str!("../ui/progress.html");
const STYLES_CSS: &str = include_str!("../ui/styles.css");
const APP_JS: &str = include_str!("../ui/app.js");

const ICON_32_RGBA: &[u8] = include_bytes!("../../../assets/cinch-icon-32.rgba");
const ICON_64_PNG: &[u8] = include_bytes!("../../../assets/cinch-icon-64.png");
const DOC_64_PNG: &[u8] = include_bytes!("../../../assets/cinch-doc-64.png");
const BANNER_JPG: &[u8] = include_bytes!("../../../assets/cinch-banner.jpg");

#[derive(Debug)]
enum UserEvent {
    IpcResult(IpcResponse),
    Progress(ProgressEvent),
    SetTheme(String),
    ExitApp,
    DroppedFiles(Vec<String>),
}

#[derive(Debug)]
enum ProgEvent {
    Progress(ProgressEvent),
    StartTask(Option<String>),
    Minimize,
    Close,
}

#[cfg(target_os = "windows")]
fn apply_windows_titlebar_theme(window: &tao::window::Window, dark: bool) {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};

    let hwnd = HWND(window.hwnd() as *mut std::ffi::c_void);
    let val: i32 = if dark { 1 } else { 0 };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &val as *const i32 as *const std::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );
    }
}

#[cfg(not(target_os = "windows"))]
fn apply_windows_titlebar_theme(_window: &tao::window::Window, _dark: bool) {}

fn build_window_icon() -> Option<tao::window::Icon> {
    tao::window::Icon::from_rgba(ICON_32_RGBA.to_vec(), 32, 32).ok()
}

fn data_uri(mime: &str, bytes: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    format!("data:{mime};base64,{b64}")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    #[cfg(target_os = "windows")]
    if !args.is_empty() && !args[0].starts_with("--") {
        unsafe {
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn AttachConsole(dwProcessId: u32) -> i32;
            }
            let _ = AttachConsole(0xFFFF_FFFF);
        }
    }

    match dispatch_args(&args) {
        LaunchMode::CliDone(code) => std::process::exit(code),
        LaunchMode::ProgressTask(task) => run_progress_window(task),
        LaunchMode::Gui {
            initial_path,
            open_add_dialog_for,
            open_extract_for,
            open_test_for,
        } => run_main_gui(initial_path, open_add_dialog_for, open_extract_for, open_test_for),
    }
}

fn run_progress_window(task: ProgressTaskKind) {
    let settings = cinch_core::settings::load_settings();
    let icon_uri = data_uri("image/png", ICON_64_PNG);

    let (win_title, op_title, op_sub) = match &task {
        ProgressTaskKind::ExtractToFolder { archive } => {
            let p = Path::new(archive);
            let fname = p.file_name().and_then(|n| n.to_str()).unwrap_or(archive);
            let stem = strip_archive_stem(p);
            let dest = p.parent().unwrap_or_else(|| Path::new(".")).join(&stem);
            (
                format!("Cinch — Extracting {fname}"),
                format!("Extracting from {fname}"),
                format!("To: {}", dest.display()),
            )
        }
        ProgressTaskKind::ExtractHere { archive } => {
            let p = Path::new(archive);
            let fname = p.file_name().and_then(|n| n.to_str()).unwrap_or(archive);
            let dest = p.parent().unwrap_or_else(|| Path::new("."));
            (
                format!("Cinch — Extracting {fname}"),
                format!("Extracting from {fname}"),
                format!("To: {}", dest.display()),
            )
        }
        ProgressTaskKind::QuickZip { paths } => {
            let first = Path::new(&paths[0]);
            let stem = if paths.len() == 1 {
                first
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("archive")
            } else {
                first
                    .parent()
                    .and_then(|d| d.file_name())
                    .and_then(|n| n.to_str())
                    .unwrap_or("archive")
            };
            (
                format!("Cinch — Creating {stem}.zip"),
                format!("Creating {stem}.zip"),
                format!("Compressing {} selected item(s)...", paths.len()),
            )
        }
        ProgressTaskKind::QuickCinch { paths } => {
            let first = Path::new(&paths[0]);
            let stem = if paths.len() == 1 {
                first
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("archive")
            } else {
                first
                    .parent()
                    .and_then(|d| d.file_name())
                    .and_then(|n| n.to_str())
                    .unwrap_or("archive")
            };
            (
                format!("Cinch — Creating {stem}.cinch"),
                format!("Creating {stem}.cinch (5% Recovery)"),
                format!("Compressing {} selected item(s)...", paths.len()),
            )
        }
    };

    let event_loop = EventLoopBuilder::<ProgEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let mut wb = WindowBuilder::new()
        .with_title(&win_title)
        .with_inner_size(LogicalSize::new(560.0, 368.0))
        .with_min_inner_size(LogicalSize::new(480.0, 340.0))
        .with_resizable(true);
    if let Some(ico) = build_window_icon() {
        wb = wb.with_window_icon(Some(ico));
    }
    let window = wb
        .build(&event_loop)
        .expect("Failed creating Cinch progress window");
    apply_windows_titlebar_theme(&window, settings.theme == "obsidian");

    let init_json = serde_json::json!({
        "theme": settings.theme,
        "title": op_title,
        "subtitle": op_sub,
    });
    let init_script = format!("window.__CINCH_PROG_INIT__ = {init_json};");
    let html: &'static str =
        Box::leak(PROGRESS_HTML.replace("__CINCH_ICON_DATA__", &icon_uri).into_boxed_str());

    let control_slot: Arc<Mutex<ProgressControl>> = Arc::new(Mutex::new(ProgressControl::new()));
    let ctrl_ipc = control_slot.clone();
    let proxy_ipc = proxy.clone();

    let webview = WebViewBuilder::new()
        .with_initialization_script(&init_script)
        .with_custom_protocol("cinchprog".into(), move |_id, _req| {
            Response::builder()
                .header("Content-Type", "text/html; charset=utf-8")
                .body(Cow::Borrowed(html.as_bytes()))
                .unwrap()
        })
        .with_ipc_handler(move |msg| {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(msg.body()) {
                match v["cmd"].as_str().unwrap_or("") {
                    "ready" => {
                        let _ = proxy_ipc.send_event(ProgEvent::StartTask(None));
                    }
                    "pause" => {
                        let p = v["paused"].as_bool().unwrap_or(true);
                        if let Ok(c) = ctrl_ipc.lock() {
                            c.set_paused(p);
                        }
                    }
                    "cancel" => {
                        if let Ok(c) = ctrl_ipc.lock() {
                            c.cancel();
                        }
                    }
                    "retry_password" => {
                        let pw = v["password"].as_str().map(|s| s.to_string());
                        let _ = proxy_ipc.send_event(ProgEvent::StartTask(pw));
                    }
                    "minimize" => {
                        let _ = proxy_ipc.send_event(ProgEvent::Minimize);
                    }
                    "close" => {
                        let _ = proxy_ipc.send_event(ProgEvent::Close);
                    }
                    _ => {}
                }
            }
        })
        .with_url("cinchprog://localhost/progress.html")
        .build(&window)
        .expect("Failed creating progress WebView2");

    let task_shared = task;
    let ctrl_runner = control_slot.clone();
    let proxy_runner = proxy.clone();

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if let Ok(c) = ctrl_runner.lock() {
                    c.cancel();
                }
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(ProgEvent::Close) => {
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(ProgEvent::Minimize) => {
                window.set_minimized(true);
            }
            Event::UserEvent(ProgEvent::Progress(ev)) => {
                if let Ok(j) = serde_json::to_string(&ev) {
                    let _ = webview
                        .evaluate_script(&format!("window.__cinchProgress && window.__cinchProgress({j});"));
                }
            }
            Event::UserEvent(ProgEvent::StartTask(pw_override)) => {
                let new_ctrl = ProgressControl::new();
                if let Ok(mut slot) = ctrl_runner.lock() {
                    *slot = new_ctrl.clone();
                }
                let t = task_shared.clone();
                let tx = proxy_runner.clone();
                thread::spawn(move || {
                    let mut on_prog = |ev: ProgressEvent| {
                        let _ = tx.send_event(ProgEvent::Progress(ev));
                    };
                    let settings = cinch_core::settings::load_settings();
                    let pw = pw_override.or_else(|| {
                        if settings.default_password.is_empty() {
                            None
                        } else {
                            Some(settings.default_password.clone())
                        }
                    });
                    match t {
                        ProgressTaskKind::ExtractToFolder { archive } => {
                            let p = Path::new(&archive);
                            let dest = p
                                .parent()
                                .unwrap_or_else(|| Path::new("."))
                                .join(strip_archive_stem(p));
                            let opts = ExtractOptions {
                                archive_path: archive,
                                dest_dir: dest.to_string_lossy().to_string(),
                                entries: vec![],
                                password: pw,
                                overwrite_mode: OverwriteMode::Overwrite,
                                path_mode: PathMode::Relative,
                                keep_broken: false,
                                open_explorer_after: false,
                                delete_archive_after: false,
                                excluded_extensions: settings.prohibited_extensions,
                            };
                            let _ = extract_archive_with_progress(
                                &opts,
                                "shell".into(),
                                new_ctrl,
                                &mut on_prog,
                            );
                        }
                        ProgressTaskKind::ExtractHere { archive } => {
                            let dest_dir = Path::new(&archive)
                                .parent()
                                .unwrap_or_else(|| Path::new("."))
                                .to_string_lossy()
                                .to_string();
                            let opts = ExtractOptions {
                                archive_path: archive,
                                dest_dir,
                                entries: vec![],
                                password: pw,
                                overwrite_mode: OverwriteMode::Overwrite,
                                path_mode: PathMode::Relative,
                                keep_broken: false,
                                open_explorer_after: false,
                                delete_archive_after: false,
                                excluded_extensions: settings.prohibited_extensions,
                            };
                            let _ = extract_archive_with_progress(
                                &opts,
                                "shell".into(),
                                new_ctrl,
                                &mut on_prog,
                            );
                        }
                        ProgressTaskKind::QuickZip { paths } => {
                            run_quick_pack_with_progress(&paths, ArchiveFormat::Zip, 0, new_ctrl, &mut on_prog);
                        }
                        ProgressTaskKind::QuickCinch { paths } => {
                            run_quick_pack_with_progress(&paths, ArchiveFormat::Cinch, 5, new_ctrl, &mut on_prog);
                        }
                    }
                });
            }
            _ => {}
        }
    });
}

fn run_quick_pack_with_progress(
    paths: &[String],
    fmt: ArchiveFormat,
    recovery_percent: u8,
    ctrl: ProgressControl,
    on_prog: &mut dyn FnMut(ProgressEvent),
) {
    let first = Path::new(&paths[0]);
    let parent = first.parent().unwrap_or_else(|| Path::new("."));
    let stem = if paths.len() == 1 {
        if first.is_dir() {
            first.file_name().and_then(|n| n.to_str()).unwrap_or("archive")
        } else {
            first.file_stem().and_then(|s| s.to_str()).unwrap_or("archive")
        }
    } else {
        parent.file_name().and_then(|n| n.to_str()).unwrap_or("archive")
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
    let _ = create_archive_with_progress(&opts, "shell".into(), ctrl, on_prog);
}

fn run_main_gui(
    initial_path: Option<String>,
    open_add_for: Vec<String>,
    open_extract_for: Option<String>,
    open_test_for: Option<String>,
) {
    let initial_settings = cinch_core::settings::load_settings();
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let mut win_builder = WindowBuilder::new()
        .with_title("Cinch — Archive Manager")
        .with_inner_size(LogicalSize::new(1280.0, 800.0))
        .with_min_inner_size(LogicalSize::new(880.0, 560.0));
    if let Some(icon) = build_window_icon() {
        win_builder = win_builder.with_window_icon(Some(icon));
    }
    let window = win_builder
        .build(&event_loop)
        .expect("Failed to create Cinch main window");

    apply_windows_titlebar_theme(&window, initial_settings.theme == "obsidian");

    let icon_uri = data_uri("image/png", ICON_64_PNG);
    let doc_uri = data_uri("image/png", DOC_64_PNG);
    let banner_uri = data_uri("image/jpeg", BANNER_JPG);

    let init_payload = serde_json::json!({
        "initial_path": initial_path,
        "open_add_for": open_add_for,
        "open_extract_for": open_extract_for,
        "open_test_for": open_test_for,
    });
    let assets_payload = serde_json::json!({
        "icon": icon_uri,
        "docIcon": doc_uri,
        "banner": banner_uri,
    });
    let init_script = format!(
        "window.__CINCH_LAUNCH__ = {init_payload}; window.__CINCH_ASSETS__ = {assets_payload};"
    );

    let assembled_html: &'static str = Box::leak(
        INDEX_HTML
            .replace("/*__CINCH_STYLES__*/", STYLES_CSS)
            .replace("/*__CINCH_SCRIPT__*/", APP_JS)
            .replace("__CINCH_ICON_DATA__", &icon_uri)
            .into_boxed_str(),
    );

    let active_ops: ActiveOpsMap = Arc::new(Mutex::new(HashMap::new()));
    let ops_ipc = active_ops.clone();
    let proxy_ipc = proxy.clone();
    let proxy_drop = proxy.clone();

    let webview = WebViewBuilder::new()
        .with_initialization_script(&init_script)
        .with_custom_protocol("cinch".into(), move |_id, request| {
            let path = request.uri().path();
            let (mime, body): (&str, Cow<'static, [u8]>) = match path {
                "/" | "/index.html" => (
                    "text/html; charset=utf-8",
                    Cow::Borrowed(assembled_html.as_bytes()),
                ),
                "/styles.css" => ("text/css; charset=utf-8", Cow::Borrowed(STYLES_CSS.as_bytes())),
                "/app.js" => (
                    "application/javascript; charset=utf-8",
                    Cow::Borrowed(APP_JS.as_bytes()),
                ),
                _ => ("text/plain; charset=utf-8", Cow::Borrowed(b"Not Found")),
            };
            Response::builder()
                .header("Content-Type", mime)
                .body(body)
                .unwrap()
        })
        .with_ipc_handler(move |msg| {
            let body = msg.body();
            let parsed: Result<IpcRequest, _> = serde_json::from_str(body);
            match parsed {
                Ok(req) => {
                    if req.method == "exit_app" {
                        let _ = proxy_ipc.send_event(UserEvent::ExitApp);
                        return;
                    }
                    if req.method == "set_window_theme" {
                        if let Some(t) = req.params["theme"].as_str() {
                            let _ = proxy_ipc.send_event(UserEvent::SetTheme(t.to_string()));
                        }
                        let _ = proxy_ipc.send_event(UserEvent::IpcResult(IpcResponse {
                            id: req.id,
                            ok: true,
                            data: Some(serde_json::json!({ "ok": true })),
                            error: None,
                        }));
                        return;
                    }
                    let tx = proxy_ipc.clone();
                    let ops = ops_ipc.clone();
                    thread::spawn(move || {
                        let tx_prog = tx.clone();
                        let mut on_prog = move |ev: ProgressEvent| {
                            let _ = tx_prog.send_event(UserEvent::Progress(ev));
                        };
                        let resp = handle_request_with_progress(req, &ops, &mut on_prog);
                        let _ = tx.send_event(UserEvent::IpcResult(resp));
                    });
                }
                Err(e) => {
                    let _ = proxy_ipc.send_event(UserEvent::IpcResult(IpcResponse {
                        id: 0,
                        ok: false,
                        data: None,
                        error: Some(format!("Malformed IPC payload: {e}")),
                    }));
                }
            }
        })
        .with_drag_drop_handler(move |ev| {
            if let DragDropEvent::Drop { paths, .. } = ev {
                let list: Vec<String> = paths
                    .into_iter()
                    .map(|p: PathBuf| p.to_string_lossy().to_string())
                    .collect();
                if !list.is_empty() {
                    let _ = proxy_drop.send_event(UserEvent::DroppedFiles(list));
                }
            }
            false
        })
        .with_url("cinch://localhost/index.html")
        .build(&window)
        .expect("Failed to initialize Cinch WebView2 surface");

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,
            Event::UserEvent(UserEvent::ExitApp) => *control_flow = ControlFlow::Exit,
            Event::UserEvent(UserEvent::SetTheme(theme)) => {
                apply_windows_titlebar_theme(&window, theme == "obsidian");
            }
            Event::UserEvent(UserEvent::Progress(ev)) => {
                if let Ok(json) = serde_json::to_string(&ev) {
                    let script =
                        format!("window.__cinchProgress && window.__cinchProgress({json});");
                    let _ = webview.evaluate_script(&script);
                }
            }
            Event::UserEvent(UserEvent::IpcResult(resp)) => {
                if let Ok(json) = serde_json::to_string(&resp) {
                    let script = format!("window.__cinchResolve && window.__cinchResolve({json});");
                    let _ = webview.evaluate_script(&script);
                }
            }
            Event::UserEvent(UserEvent::DroppedFiles(paths)) => {
                if let Ok(json) = serde_json::to_string(&paths) {
                    let script = format!("window.__cinchDrop && window.__cinchDrop({json});");
                    let _ = webview.evaluate_script(&script);
                }
            }
            _ => {}
        }
    });
}
