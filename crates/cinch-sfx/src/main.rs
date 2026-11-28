#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use zip::ZipArchive;

const SFX_MARKER: &[u8; 8] = b"CNCHSFX1";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SfxConfig {
    title: String,
    welcome_text: String,
    default_path: String,
    silent: bool,
    overwrite: bool,
    run_after: String,
    open_folder_after: bool,
}

impl Default for SfxConfig {
    fn default() -> Self {
        Self {
            title: "Cinch Self-Extracting Archive".to_string(),
            welcome_text: "Choose destination folder to extract files.".to_string(),
            default_path: ".".to_string(),
            silent: false,
            overwrite: true,
            run_after: String::new(),
            open_folder_after: true,
        }
    }
}

struct SliceReader {
    file: File,
    start: u64,
    len: u64,
    pos: u64,
}

impl SliceReader {
    fn new(mut file: File, start: u64, len: u64) -> std::io::Result<Self> {
        file.seek(SeekFrom::Start(start))?;
        Ok(Self {
            file,
            start,
            len,
            pos: 0,
        })
    }
}

impl Read for SliceReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.len {
            return Ok(0);
        }
        let avail = (self.len - self.pos).min(buf.len() as u64) as usize;
        let n = self.file.read(&mut buf[..avail])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SliceReader {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let target: i64 = match pos {
            SeekFrom::Start(s) => s as i64,
            SeekFrom::End(e) => self.len as i64 + e,
            SeekFrom::Current(c) => self.pos as i64 + c,
        };
        if target < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Negative seek",
            ));
        }
        let clamped = (target as u64).min(self.len);
        self.file.seek(SeekFrom::Start(self.start + clamped))?;
        self.pos = clamped;
        Ok(self.pos)
    }
}

fn sanitize_rel_path(raw: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for comp in Path::new(&raw.replace('\\', "/")).components() {
        match comp {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn read_sfx_layout(exe_path: &Path) -> Result<(u64, u64, SfxConfig), String> {
    let mut f = File::open(exe_path).map_err(|e| format!("Cannot open self executable: {e}"))?;
    let total = f.metadata().map_err(|e| e.to_string())?.len();
    if total < 28 {
        return Err("No embedded Cinch archive payload found.".to_string());
    }
    f.seek(SeekFrom::End(-28)).map_err(|e| e.to_string())?;
    let mut tail = [0u8; 28];
    f.read_exact(&mut tail).map_err(|e| e.to_string())?;
    if &tail[20..28] != SFX_MARKER {
        return Err("This is the bare Cinch SFX stub (no archive attached).".to_string());
    }
    let stub_size = u64::from_le_bytes(tail[0..8].try_into().unwrap());
    let zip_len = u64::from_le_bytes(tail[8..16].try_into().unwrap());
    let cfg_len = u32::from_le_bytes(tail[16..20].try_into().unwrap()) as u64;
    if stub_size + zip_len + cfg_len + 28 != total {
        return Err("Corrupt Cinch SFX trailer layout.".to_string());
    }
    f.seek(SeekFrom::Start(stub_size + zip_len))
        .map_err(|e| e.to_string())?;
    let mut cfg_buf = vec![0u8; cfg_len as usize];
    f.read_exact(&mut cfg_buf).map_err(|e| e.to_string())?;
    let cfg: SfxConfig = serde_json::from_slice(&cfg_buf).unwrap_or_default();
    Ok((stub_size, zip_len, cfg))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe_path = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Cinch SFX error: {e}");
            std::process::exit(1);
        }
    };

    let (zip_offset, zip_len, cfg) = match read_sfx_layout(&exe_path) {
        Ok(v) => v,
        Err(msg) => {
            if !args.iter().any(|a| a == "-s" || a == "--silent") {
                rfd::MessageDialog::new()
                    .set_title("Cinch SFX")
                    .set_description(&msg)
                    .set_level(rfd::MessageLevel::Info)
                    .show();
            } else {
                eprintln!("{msg}");
            }
            std::process::exit(1);
        }
    };

    let mut cli_out: Option<PathBuf> = None;
    let mut silent = cfg.silent;
    let mut test_only = false;
    let mut list_only = false;
    let mut password: Option<String> = None;

    for a in &args {
        if let Some(dir) = a.strip_prefix("-o") {
            cli_out = Some(PathBuf::from(dir));
        } else if a == "-s" || a == "-y" || a == "--silent" {
            silent = true;
        } else if a == "-t" || a == "--test" {
            test_only = true;
        } else if a == "-l" || a == "--list" {
            list_only = true;
        } else if let Some(pw) = a.strip_prefix("-p") {
            password = Some(pw.to_string());
        }
    }

    let file = match File::open(&exe_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("Open failed: {e}");
            std::process::exit(1);
        }
    };
    let reader = match SliceReader::new(file, zip_offset, zip_len) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Seek failed: {e}");
            std::process::exit(1);
        }
    };
    let mut archive = match ZipArchive::new(reader) {
        Ok(a) => a,
        Err(e) => {
            if !silent {
                rfd::MessageDialog::new()
                    .set_title(&cfg.title)
                    .set_description(&format!("Embedded archive is corrupt: {e}"))
                    .set_level(rfd::MessageLevel::Error)
                    .show();
            }
            std::process::exit(2);
        }
    };

    if list_only {
        for i in 0..archive.len() {
            if let Ok(entry) = archive.by_index_raw(i) {
                let name = entry.name().unwrap_or_default();
                println!("{}\t{}", entry.size(), name);
            }
        }
        return;
    }

    if test_only {
        let mut errs = 0usize;
        for i in 0..archive.len() {
            let res = if let Some(ref pw) = password {
                archive.by_index_decrypt(i, pw.as_bytes())
            } else {
                archive.by_index(i)
            };
            match res {
                Ok(mut f) => {
                    let mut sink = std::io::sink();
                    if std::io::copy(&mut f, &mut sink).is_err() {
                        errs += 1;
                    }
                }
                Err(_) => errs += 1,
            }
        }
        if errs > 0 {
            eprintln!("SFX test failed: {errs} error(s)");
            std::process::exit(3);
        }
        println!("SFX test OK ({} entries)", archive.len());
        return;
    }

    let default_dir = if cfg.default_path.is_empty() || cfg.default_path == "." {
        exe_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    } else {
        PathBuf::from(&cfg.default_path)
    };

    let dest_dir = if let Some(d) = cli_out {
        d
    } else if silent {
        default_dir
    } else {
        let picked = rfd::FileDialog::new()
            .set_title(&format!("{} — {}", cfg.title, cfg.welcome_text))
            .set_directory(&default_dir)
            .pick_folder();
        match picked {
            Some(p) => p,
            None => return,
        }
    };

    if let Err(e) = fs::create_dir_all(&dest_dir) {
        if !silent {
            rfd::MessageDialog::new()
                .set_title(&cfg.title)
                .set_description(&format!("Failed creating destination folder: {e}"))
                .set_level(rfd::MessageLevel::Error)
                .show();
        }
        std::process::exit(4);
    }

    let mut extracted = 0usize;
    for i in 0..archive.len() {
        let entry_res = if let Some(ref pw) = password {
            archive.by_index_decrypt(i, pw.as_bytes())
        } else {
            archive.by_index(i)
        };
        let mut entry = match entry_res {
            Ok(e) => e,
            Err(e) => {
                if !silent {
                    rfd::MessageDialog::new()
                        .set_title(&cfg.title)
                        .set_description(&format!("Extraction error on entry #{i}: {e}"))
                        .set_level(rfd::MessageLevel::Error)
                        .show();
                }
                std::process::exit(5);
            }
        };
        let entry_name = entry.name().unwrap_or_default().to_string();
        let Some(rel) = sanitize_rel_path(&entry_name) else {
            continue;
        };
        let target = dest_dir.join(rel);
        if entry.is_dir() {
            let _ = fs::create_dir_all(&target);
        } else {
            if target.exists() && !cfg.overwrite {
                continue;
            }
            if let Some(parent) = target.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(mut out) = File::create(&target) {
                if std::io::copy(&mut entry, &mut out).is_ok() {
                    extracted += 1;
                }
            }
        }
    }

    if !cfg.run_after.is_empty() {
        let run_path = dest_dir.join(&cfg.run_after);
        if run_path.exists() {
            let _ = std::process::Command::new(run_path)
                .current_dir(&dest_dir)
                .spawn();
        }
    }

    if cfg.open_folder_after && !silent {
        let _ = std::process::Command::new("explorer.exe")
            .arg(&dest_dir)
            .spawn();
    }

    if !silent {
        rfd::MessageDialog::new()
            .set_title(&cfg.title)
            .set_description(&format!(
                "Successfully extracted {extracted} file(s) to:\n{}",
                dest_dir.display()
            ))
            .set_level(rfd::MessageLevel::Info)
            .show();
    }
}
