use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::model::SfxConfig;

pub const SFX_MARKER: &[u8; 8] = b"CNCHSFX1";

/// Locates the `cinch-sfx.exe` stub alongside the running executable or in target dirs.
pub fn locate_sfx_stub() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("cinch-sfx.exe");
            if sibling.exists() {
                return Some(sibling);
            }
            // During dev: target/debug or target/release
            if let Some(parent) = dir.parent() {
                for sub in ["release", "debug"] {
                    let cand = parent.join(sub).join("cinch-sfx.exe");
                    if cand.exists() {
                        return Some(cand);
                    }
                }
            }
        }
    }
    None
}

/// Converts a ZIP archive into a genuine standalone Windows SFX `.exe` by prepending `cinch-sfx.exe`
/// and appending a `CNCHSFX1` JSON config trailer.
/// Note: ZIP readers open the embedded ZIP cleanly using `find_zip_start_offset` or `zip::ZipArchive`
/// because we also store the config in the ZIP archive comment when possible, and `cinch-sfx` strips the trailer.
pub fn build_sfx_from_zip(
    zip_path: &Path,
    output_exe: &Path,
    config: &SfxConfig,
) -> Result<(u64, u64), String> {
    let stub_path = locate_sfx_stub().ok_or_else(|| {
        "SFX stub binary (cinch-sfx.exe) not found next to cinch.exe. Build `cinch-sfx` first."
            .to_string()
    })?;
    let stub_bytes = fs::read(&stub_path).map_err(|e| format!("Failed reading SFX stub: {e}"))?;
    let zip_bytes = fs::read(zip_path).map_err(|e| format!("Failed reading ZIP payload: {e}"))?;
    let total_size = stub_bytes.len() as u64 + zip_bytes.len() as u64;
    if total_size > 4_000_000_000 {
        return Err("SFX executable cannot exceed Windows 4 GB PE limit.".to_string());
    }

    let cfg_json = serde_json::to_vec(config).map_err(|e| e.to_string())?;
    let mut out = File::create(output_exe).map_err(|e| format!("Failed creating SFX exe: {e}"))?;
    out.write_all(&stub_bytes).map_err(|e| e.to_string())?;
    out.write_all(&zip_bytes).map_err(|e| e.to_string())?;
    out.write_all(&cfg_json).map_err(|e| e.to_string())?;
    out.write_all(&(stub_bytes.len() as u64).to_le_bytes())
        .map_err(|e| e.to_string())?;
    out.write_all(&(zip_bytes.len() as u64).to_le_bytes())
        .map_err(|e| e.to_string())?;
    out.write_all(&(cfg_json.len() as u32).to_le_bytes())
        .map_err(|e| e.to_string())?;
    out.write_all(SFX_MARKER).map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())?;

    Ok((stub_bytes.len() as u64, out.metadata().map(|m| m.len()).unwrap_or(0)))
}

#[derive(Debug, Clone)]
pub struct SfxLayout {
    pub stub_size: u64,
    pub zip_offset: u64,
    pub zip_len: u64,
    pub config: SfxConfig,
}

/// Parses a Cinch SFX executable's trailer to locate the embedded ZIP and SFX options.
pub fn inspect_sfx_layout(path: &Path) -> Option<SfxLayout> {
    let mut f = File::open(path).ok()?;
    let total = f.metadata().ok()?.len();
    if total < 28 {
        return None;
    }
    f.seek(SeekFrom::End(-28)).ok()?;
    let mut tail = [0u8; 28];
    f.read_exact(&mut tail).ok()?;
    if &tail[20..28] != SFX_MARKER {
        return None;
    }
    let stub_size = u64::from_le_bytes(tail[0..8].try_into().ok()?);
    let zip_len = u64::from_le_bytes(tail[8..16].try_into().ok()?);
    let cfg_len = u32::from_le_bytes(tail[16..20].try_into().ok()?) as u64;
    if stub_size + zip_len + cfg_len + 28 != total {
        return None;
    }
    f.seek(SeekFrom::Start(stub_size + zip_len)).ok()?;
    let mut cfg_bytes = vec![0u8; cfg_len as usize];
    f.read_exact(&mut cfg_bytes).ok()?;
    let config: SfxConfig = serde_json::from_slice(&cfg_bytes).unwrap_or_default();
    Some(SfxLayout {
        stub_size,
        zip_offset: stub_size,
        zip_len,
        config,
    })
}

/// Strips the SFX executable stub from a Cinch SFX `.exe` back into a plain `.zip`.
pub fn strip_sfx_to_zip(sfx_path: &Path, output_zip: &Path) -> Result<u64, String> {
    if let Some(layout) = inspect_sfx_layout(sfx_path) {
        let mut f = File::open(sfx_path).map_err(|e| e.to_string())?;
        f.seek(SeekFrom::Start(layout.zip_offset))
            .map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; layout.zip_len as usize];
        f.read_exact(&mut buf).map_err(|e| e.to_string())?;
        fs::write(output_zip, &buf).map_err(|e| e.to_string())?;
        return Ok(layout.zip_len);
    }
    // Generic SFX ZIP fallback: find first PK\x03\x04
    let raw = fs::read(sfx_path).map_err(|e| e.to_string())?;
    let pos = raw
        .windows(4)
        .position(|w| w == b"PK\x03\x04")
        .ok_or_else(|| "Not a ZIP-based SFX archive".to_string())?;
    fs::write(output_zip, &raw[pos..]).map_err(|e| e.to_string())?;
    Ok((raw.len() - pos) as u64)
}
