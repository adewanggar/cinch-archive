use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;

use chrono::{DateTime, TimeZone, Utc};

use crate::formats::format_file_type;
use crate::model::{ArchiveFormat, FileEntry};

#[derive(Debug, Clone)]
pub struct RarParsed {
    pub format: ArchiveFormat,
    pub entries: Vec<FileEntry>,
    pub comment: String,
    pub solid: bool,
    pub locked: bool,
    pub has_recovery: bool,
    pub encrypted_headers: bool,
    pub is_volume: bool,
    pub volume_number: Option<u64>,
}

/// Pure-Rust clean-room RAR4 / RAR5 container header parser.
pub fn parse_rar(path: &Path) -> Result<RarParsed, String> {
    let mut f = File::open(path).map_err(|e| format!("Failed to open RAR file: {e}"))?;
    let mut sig = [0u8; 8];
    let n = f.read(&mut sig).map_err(|e| format!("Read error: {e}"))?;
    if n >= 8 && &sig == b"Rar!\x1a\x07\x01\x00" {
        parse_rar5(&mut f)
    } else if n >= 7 && &sig[..7] == b"Rar!\x1a\x07\x00" {
        f.seek(SeekFrom::Start(7)).map_err(|e| e.to_string())?;
        parse_rar4(&mut f)
    } else {
        Err("Not a valid RAR4 or RAR5 archive signature".to_string())
    }
}

fn read_vint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut result: u64 = 0;
    let mut shift = 0u32;
    while *pos < buf.len() && shift < 64 {
        let b = buf[*pos];
        *pos += 1;
        result |= ((b & 0x7F) as u64) << shift;
        if (b & 0x80) == 0 {
            return Some(result);
        }
        shift += 7;
    }
    None
}

fn read_vint_file<R: Read>(r: &mut R) -> Option<u64> {
    let mut result: u64 = 0;
    let mut shift = 0u32;
    let mut b = [0u8; 1];
    while shift < 64 {
        if r.read_exact(&mut b).is_err() {
            return None;
        }
        result |= ((b[0] & 0x7F) as u64) << shift;
        if (b[0] & 0x80) == 0 {
            return Some(result);
        }
        shift += 7;
    }
    None
}

fn parse_rar5(f: &mut File) -> Result<RarParsed, String> {
    let file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut parsed = RarParsed {
        format: ArchiveFormat::Rar5,
        entries: Vec::new(),
        comment: String::new(),
        solid: false,
        locked: false,
        has_recovery: false,
        encrypted_headers: false,
        is_volume: false,
        volume_number: None,
    };

    loop {
        let cur = f.stream_position().unwrap_or(file_len);
        if cur + 6 >= file_len {
            break;
        }
        let mut crc_buf = [0u8; 4];
        if f.read_exact(&mut crc_buf).is_err() {
            break;
        }
        let header_size = match read_vint_file(f) {
            Some(sz) if sz > 0 && sz < 16 * 1024 * 1024 => sz as usize,
            _ => break,
        };
        let mut hbuf = vec![0u8; header_size];
        if f.read_exact(&mut hbuf).is_err() {
            break;
        }
        let mut pos = 0usize;
        let Some(htype) = read_vint(&hbuf, &mut pos) else {
            break;
        };
        let Some(hflags) = read_vint(&hbuf, &mut pos) else {
            break;
        };
        let extra_size = if (hflags & 0x0001) != 0 {
            read_vint(&hbuf, &mut pos).unwrap_or(0) as usize
        } else {
            0
        };
        let data_size = if (hflags & 0x0002) != 0 {
            read_vint(&hbuf, &mut pos).unwrap_or(0)
        } else {
            0
        };
        let data_start = f.stream_position().unwrap_or(file_len);

        match htype {
            1 => {
                // Main archive header
                let aflags = read_vint(&hbuf, &mut pos).unwrap_or(0);
                parsed.is_volume = (aflags & 0x0001) != 0;
                parsed.solid = (aflags & 0x0004) != 0;
                parsed.has_recovery = (aflags & 0x0008) != 0;
                parsed.locked = (aflags & 0x0010) != 0;
                if (aflags & 0x0002) != 0 {
                    parsed.volume_number = read_vint(&hbuf, &mut pos);
                }
            }
            2 => {
                // File header
                let fflags = read_vint(&hbuf, &mut pos).unwrap_or(0);
                let unpacked_size = read_vint(&hbuf, &mut pos).unwrap_or(0);
                let attrs = read_vint(&hbuf, &mut pos).unwrap_or(0);
                let mtime = if (fflags & 0x0002) != 0 && pos + 4 <= hbuf.len() {
                    let ts = u32::from_le_bytes([
                        hbuf[pos],
                        hbuf[pos + 1],
                        hbuf[pos + 2],
                        hbuf[pos + 3],
                    ]);
                    pos += 4;
                    Utc.timestamp_opt(ts as i64, 0)
                        .single()
                        .map(|d: DateTime<Utc>| d.format("%Y-%m-%d %H:%M:%S").to_string())
                } else {
                    None
                };
                let crc32 = if (fflags & 0x0004) != 0 && pos + 4 <= hbuf.len() {
                    let c = u32::from_le_bytes([
                        hbuf[pos],
                        hbuf[pos + 1],
                        hbuf[pos + 2],
                        hbuf[pos + 3],
                    ]);
                    pos += 4;
                    Some(format!("{c:08X}"))
                } else {
                    None
                };
                let comp_info = read_vint(&hbuf, &mut pos).unwrap_or(0);
                let _host_os = read_vint(&hbuf, &mut pos).unwrap_or(0);
                let name_len = read_vint(&hbuf, &mut pos).unwrap_or(0) as usize;
                let full_path = if pos + name_len <= hbuf.len() {
                    String::from_utf8_lossy(&hbuf[pos..pos + name_len]).replace('\\', "/")
                } else {
                    String::new()
                };
                let method_code = (comp_info >> 7) & 0x07;
                let method = match method_code {
                    0 => "Store",
                    1 => "RAR5 Fastest",
                    2 => "RAR5 Fast",
                    3 => "RAR5 Normal",
                    4 => "RAR5 Good",
                    5 => "RAR5 Best",
                    _ => "RAR5",
                }
                .to_string();

                // Check extra area for encryption record (type 0x01)
                let mut encrypted = false;
                if extra_size > 0 && extra_size <= hbuf.len() {
                    let mut epos = hbuf.len() - extra_size;
                    while epos < hbuf.len() {
                        let Some(rsize) = read_vint(&hbuf, &mut epos) else {
                            break;
                        };
                        let rec_end = (epos + rsize as usize).min(hbuf.len());
                        if let Some(rtype) = read_vint(&hbuf, &mut epos) {
                            if rtype == 0x01 {
                                encrypted = true;
                            }
                        }
                        epos = rec_end;
                    }
                }

                let is_dir = (fflags & 0x0001) != 0;
                let name = full_path
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or(&full_path)
                    .to_string();
                let ratio = if unpacked_size > 0 {
                    (data_size as f32 / unpacked_size as f32) * 100.0
                } else {
                    0.0
                };
                parsed.entries.push(FileEntry {
                    file_type: format_file_type(&name, is_dir),
                    name,
                    path: full_path,
                    is_dir,
                    size: unpacked_size,
                    packed_size: data_size,
                    ratio,
                    modified: mtime,
                    created: None,
                    accessed: None,
                    attributes: format!("0x{attrs:X}"),
                    crc32,
                    blake2: None,
                    encrypted,
                    method,
                    is_archive: false,
                    comment: None,
                });
            }
            3 => {
                // Service header (CMT / RR / QO)
                let _fflags = read_vint(&hbuf, &mut pos).unwrap_or(0);
                let _unpacked = read_vint(&hbuf, &mut pos).unwrap_or(0);
                let _attrs = read_vint(&hbuf, &mut pos).unwrap_or(0);
                let _comp = read_vint(&hbuf, &mut pos).unwrap_or(0);
                let _host = read_vint(&hbuf, &mut pos).unwrap_or(0);
                let name_len = read_vint(&hbuf, &mut pos).unwrap_or(0) as usize;
                let sname = if pos + name_len <= hbuf.len() {
                    String::from_utf8_lossy(&hbuf[pos..pos + name_len]).to_string()
                } else {
                    String::new()
                };
                if sname == "RR" {
                    parsed.has_recovery = true;
                } else if sname == "CMT" && data_size > 0 && data_size <= 65536 {
                    let mut cmt = vec![0u8; data_size as usize];
                    if f.read_exact(&mut cmt).is_ok() {
                        parsed.comment = String::from_utf8_lossy(&cmt).to_string();
                    }
                }
            }
            4 => {
                parsed.encrypted_headers = true;
                break;
            }
            5 => break, // End of archive
            _ => {}
        }

        let next_pos = data_start.saturating_add(data_size);
        if next_pos <= cur || next_pos >= file_len {
            break;
        }
        if f.seek(SeekFrom::Start(next_pos)).is_err() {
            break;
        }
    }

    Ok(parsed)
}

fn parse_rar4(f: &mut File) -> Result<RarParsed, String> {
    let file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut parsed = RarParsed {
        format: ArchiveFormat::Rar4,
        entries: Vec::new(),
        comment: String::new(),
        solid: false,
        locked: false,
        has_recovery: false,
        encrypted_headers: false,
        is_volume: false,
        volume_number: None,
    };

    loop {
        let cur = f.stream_position().unwrap_or(file_len);
        if cur + 7 > file_len {
            break;
        }
        let mut hdr = [0u8; 7];
        if f.read_exact(&mut hdr).is_err() {
            break;
        }
        let htype = hdr[2];
        let hflags = u16::from_le_bytes([hdr[3], hdr[4]]);
        let hsize = u16::from_le_bytes([hdr[5], hdr[6]]) as u64;
        if hsize < 7 {
            break;
        }
        let body_len = (hsize - 7) as usize;
        let mut body = vec![0u8; body_len];
        if f.read_exact(&mut body).is_err() {
            break;
        }
        let mut add_size: u64 = 0;
        if (hflags & 0x8000) != 0 && body.len() >= 4 {
            add_size = u32::from_le_bytes([body[0], body[1], body[2], body[3]]) as u64;
        }

        match htype {
            0x73 => {
                parsed.is_volume = (hflags & 0x0001) != 0;
                parsed.solid = (hflags & 0x0008) != 0;
                parsed.locked = (hflags & 0x0004) != 0;
                parsed.has_recovery = (hflags & 0x0040) != 0;
                parsed.encrypted_headers = (hflags & 0x0080) != 0;
                if parsed.encrypted_headers {
                    break;
                }
            }
            0x74 => {
                // RAR4 file header
                if body.len() >= 25 {
                    let pack_low = u32::from_le_bytes([body[0], body[1], body[2], body[3]]) as u64;
                    let unp_low = u32::from_le_bytes([body[4], body[5], body[6], body[7]]) as u64;
                    let crc = u32::from_le_bytes([body[9], body[10], body[11], body[12]]);
                    let method_b = body[18];
                    let name_len = u16::from_le_bytes([body[19], body[20]]) as usize;
                    let attrs = u32::from_le_bytes([body[21], body[22], body[23], body[24]]);
                    let mut offset = 25usize;
                    let mut pack_size = pack_low;
                    let mut unp_size = unp_low;
                    if (hflags & 0x0100) != 0 && body.len() >= offset + 8 {
                        let hi_pack = u32::from_le_bytes([
                            body[offset],
                            body[offset + 1],
                            body[offset + 2],
                            body[offset + 3],
                        ]) as u64;
                        let hi_unp = u32::from_le_bytes([
                            body[offset + 4],
                            body[offset + 5],
                            body[offset + 6],
                            body[offset + 7],
                        ]) as u64;
                        pack_size |= hi_pack << 32;
                        unp_size |= hi_unp << 32;
                        offset += 8;
                    }
                    add_size = pack_size;
                    let full_path = if offset + name_len <= body.len() {
                        String::from_utf8_lossy(&body[offset..offset + name_len]).replace('\\', "/")
                    } else {
                        String::new()
                    };
                    let is_dir = (hflags & 0x00E0) == 0x00E0;
                    let encrypted = (hflags & 0x0004) != 0;
                    let name = full_path
                        .trim_end_matches('/')
                        .rsplit('/')
                        .next()
                        .unwrap_or(&full_path)
                        .to_string();
                    let ratio = if unp_size > 0 {
                        (pack_size as f32 / unp_size as f32) * 100.0
                    } else {
                        0.0
                    };
                    let method = match method_b {
                        0x30 => "Store",
                        0x31 => "RAR4 Fastest",
                        0x32 => "RAR4 Fast",
                        0x33 => "RAR4 Normal",
                        0x34 => "RAR4 Good",
                        0x35 => "RAR4 Best",
                        _ => "RAR4",
                    }
                    .to_string();
                    parsed.entries.push(FileEntry {
                        file_type: format_file_type(&name, is_dir),
                        name,
                        path: full_path,
                        is_dir,
                        size: unp_size,
                        packed_size: pack_size,
                        ratio,
                        modified: None,
                        created: None,
                        accessed: None,
                        attributes: format!("0x{attrs:X}"),
                        crc32: Some(format!("{crc:08X}")),
                        blake2: None,
                        encrypted,
                        method,
                        is_archive: false,
                        comment: None,
                    });
                }
            }
            0x7B => break,
            _ => {}
        }

        let next = cur.saturating_add(hsize).saturating_add(add_size);
        if next <= cur || next >= file_len {
            break;
        }
        if f.seek(SeekFrom::Start(next)).is_err() {
            break;
        }
    }
    Ok(parsed)
}

/// Locate an optional installed `UnRAR.exe` / `unrar` binary on the host for RAR decompression.
pub fn find_unrar_binary() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from(r"C:\Program Files\WinRAR\UnRAR.exe"),
        PathBuf::from(r"C:\Program Files (x86)\WinRAR\UnRAR.exe"),
    ];
    for c in candidates {
        if c.exists() {
            return Some(c);
        }
    }
    if let Ok(paths) = std::env::var("PATH") {
        for dir in std::env::split_paths(&paths) {
            let p = dir.join("UnRAR.exe");
            if p.exists() {
                return Some(p);
            }
            let p2 = dir.join("unrar.exe");
            if p2.exists() {
                return Some(p2);
            }
        }
    }
    None
}

pub fn extract_rar_via_unrar_with_progress<F: FnMut(&str)>(
    archive: &Path,
    dest_dir: &Path,
    entries: &[String],
    password: Option<&str>,
    flat: bool,
    overwrite: bool,
    mut on_file: F,
) -> Result<String, String> {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    let bin = find_unrar_binary().ok_or_else(|| {
        "RAR decompression requires UnRAR.exe on this system (header inspection is built-in)."
            .to_string()
    })?;
    let mut cmd = Command::new(bin);
    cmd.arg(if flat { "e" } else { "x" });
    cmd.arg(if overwrite { "-o+" } else { "-o-" });
    cmd.arg("-y");
    if let Some(pw) = password.filter(|s| !s.is_empty()) {
        cmd.arg(format!("-p{pw}"));
    } else {
        cmd.arg("-p-");
    }
    cmd.arg(archive);
    for e in entries {
        cmd.arg(e);
    }
    let mut dest_str = dest_dir.to_string_lossy().to_string();
    if !dest_str.ends_with('\\') && !dest_str.ends_with('/') {
        dest_str.push('\\');
    }
    cmd.arg(dest_str);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to invoke UnRAR: {e}"))?;

    let mut log = String::new();
    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Extracting ") {
                let name = rest.split_whitespace().next().unwrap_or(rest);
                on_file(name);
            }
            log.push_str(&line);
            log.push('\n');
        }
    }

    let out = child
        .wait_with_output()
        .map_err(|e| format!("Failed waiting for UnRAR: {e}"))?;
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if !out.status.success() {
        return Err(format!("UnRAR exited with error: {stderr}\n{log}"));
    }
    Ok(log)
}

pub fn extract_rar_via_unrar(
    archive: &Path,
    dest_dir: &Path,
    entries: &[String],
    password: Option<&str>,
    flat: bool,
    overwrite: bool,
) -> Result<String, String> {
    extract_rar_via_unrar_with_progress(archive, dest_dir, entries, password, flat, overwrite, |_| {})
}

pub fn test_rar_via_unrar(archive: &Path, password: Option<&str>) -> Result<(bool, String), String> {
    let bin = find_unrar_binary().ok_or_else(|| {
        "RAR stream test requires UnRAR.exe on this system.".to_string()
    })?;
    let mut cmd = Command::new(bin);
    cmd.arg("t").arg("-y");
    if let Some(pw) = password.filter(|s| !s.is_empty()) {
        cmd.arg(format!("-p{pw}"));
    } else {
        cmd.arg("-p-");
    }
    cmd.arg(archive);
    let out = cmd
        .output()
        .map_err(|e| format!("Failed to run UnRAR test: {e}"))?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok((out.status.success(), combined))
}
