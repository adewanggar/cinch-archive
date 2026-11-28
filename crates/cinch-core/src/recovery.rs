use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crc32fast::Hasher as Crc32;
use reed_solomon_erasure::galois_8::ReedSolomon;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::model::{ProtectResult, RepairResult};

pub const RECOVERY_MAGIC: &[u8; 8] = b"CNCHREC1";
pub const LOCK_EXT: &str = ".cinch.lock";
pub const REV_EXT: &str = ".cinch.rev";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoveryHeader {
    pub payload_len: u64,
    pub payload_sha256: String,
    pub data_shards: usize,
    pub parity_shards: usize,
    pub shard_size: usize,
    pub recovery_percent: u8,
    pub data_crcs: Vec<u32>,
    pub parity_crcs: Vec<u32>,
}

/// A Seek+Read wrapper exposing only `0..limit` of an underlying file (used to strip Cinch trailers).
pub struct BoundedReader<R> {
    inner: R,
    limit: u64,
    pos: u64,
}

impl<R: Read + Seek> BoundedReader<R> {
    pub fn new(mut inner: R, limit: u64) -> std::io::Result<Self> {
        inner.seek(SeekFrom::Start(0))?;
        Ok(Self {
            inner,
            limit,
            pos: 0,
        })
    }
}

impl<R: Read + Seek> Read for BoundedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.limit {
            return Ok(0);
        }
        let max = (self.limit - self.pos).min(buf.len() as u64) as usize;
        let n = self.inner.read(&mut buf[..max])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl<R: Read + Seek> Seek for BoundedReader<R> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let target: i64 = match pos {
            SeekFrom::Start(s) => s as i64,
            SeekFrom::End(e) => self.limit as i64 + e,
            SeekFrom::Current(c) => self.pos as i64 + c,
        };
        if target < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Negative seek position",
            ));
        }
        let clamped = (target as u64).min(self.limit);
        self.pos = self.inner.seek(SeekFrom::Start(clamped))?;
        Ok(self.pos)
    }
}

pub fn recovery_sidecar_path(archive: &Path) -> PathBuf {
    let mut os = archive.as_os_str().to_os_string();
    os.push(REV_EXT);
    PathBuf::from(os)
}

pub fn lock_sidecar_path(archive: &Path) -> PathBuf {
    let mut os = archive.as_os_str().to_os_string();
    os.push(LOCK_EXT);
    PathBuf::from(os)
}

pub fn is_archive_locked(archive: &Path) -> bool {
    if lock_sidecar_path(archive).exists() {
        return true;
    }
    if let Ok(meta) = fs::metadata(archive) {
        if meta.permissions().readonly() {
            return true;
        }
    }
    false
}

pub fn lock_archive(archive: &Path) -> Result<(), String> {
    if !archive.exists() {
        return Err("Archive does not exist".to_string());
    }
    let mut f = File::open(archive).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut f, &mut hasher).map_err(|e| e.to_string())?;
    let sha = format!("{:x}", hasher.finalize());

    let lock_path = lock_sidecar_path(archive);
    let payload = format!("CNCHLCK1\nsha256={sha}\n");
    fs::write(&lock_path, payload).map_err(|e| format!("Failed writing lock marker: {e}"))?;

    if let Ok(meta) = fs::metadata(archive) {
        let mut perms = meta.permissions();
        perms.set_readonly(true);
        let _ = fs::set_permissions(archive, perms);
    }
    Ok(())
}

/// Inspect if an archive has an embedded `CNCHREC1` trailer and return `(payload_len, header, parity_offset)`.
pub fn detect_embedded_recovery(path: &Path) -> Option<(u64, RecoveryHeader, u64)> {
    let mut f = File::open(path).ok()?;
    let total = f.metadata().ok()?.len();
    if total < 20 {
        return None;
    }
    f.seek(SeekFrom::End(-16)).ok()?;
    let mut tail = [0u8; 16];
    f.read_exact(&mut tail).ok()?;
    if &tail[8..16] != RECOVERY_MAGIC {
        return None;
    }
    let record_len = u64::from_le_bytes(tail[0..8].try_into().ok()?);
    if record_len + 16 > total || record_len < 16 {
        return None;
    }
    let record_start = total - 16 - record_len;
    f.seek(SeekFrom::Start(record_start)).ok()?;
    let mut hdr_len_bytes = [0u8; 4];
    f.read_exact(&mut hdr_len_bytes).ok()?;
    let hdr_len = u32::from_le_bytes(hdr_len_bytes) as usize;
    if hdr_len == 0 || hdr_len > 1024 * 1024 {
        return None;
    }
    let mut hdr_json = vec![0u8; hdr_len];
    f.read_exact(&mut hdr_json).ok()?;
    let hdr: RecoveryHeader = serde_json::from_slice(&hdr_json).ok()?;
    let parity_offset = record_start + 4 + hdr_len as u64;
    Some((hdr.payload_len, hdr, parity_offset))
}

pub fn detect_recovery_info(path: &Path) -> Option<(RecoveryHeader, bool)> {
    if let Some((_, hdr, _)) = detect_embedded_recovery(path) {
        return Some((hdr, true));
    }
    let sidecar = recovery_sidecar_path(path);
    if sidecar.exists() {
        if let Some((hdr, _)) = read_sidecar_recovery(&sidecar) {
            return Some((hdr, false));
        }
    }
    None
}

fn read_sidecar_recovery(sidecar: &Path) -> Option<(RecoveryHeader, Vec<u8>)> {
    let data = fs::read(sidecar).ok()?;
    if data.len() < 12 || &data[0..8] != RECOVERY_MAGIC {
        return None;
    }
    let hdr_len = u32::from_le_bytes(data[8..12].try_into().ok()?) as usize;
    if 12 + hdr_len > data.len() {
        return None;
    }
    let hdr: RecoveryHeader = serde_json::from_slice(&data[12..12 + hdr_len]).ok()?;
    let parity = data[12 + hdr_len..].to_vec();
    Some((hdr, parity))
}

/// Returns the true archive payload length (stripping any embedded Cinch recovery trailer).
pub fn effective_payload_len(path: &Path) -> u64 {
    if let Some((payload_len, _, _)) = detect_embedded_recovery(path) {
        return payload_len;
    }
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn crc32_of(slice: &[u8]) -> u32 {
    let mut h = Crc32::new();
    h.update(slice);
    h.finalize()
}

/// Generates a real Reed-Solomon GF(2^8) recovery record for an archive.
/// For `.cinch` archives, embeds the recovery trailer directly inside the archive.
/// For `.zip` and all other formats, writes a companion `<archive>.cinch.rev` recovery volume
/// so the original archive remains 100% compatible with third-party readers.
pub fn protect_archive(archive: &Path, recovery_percent: u8) -> Result<ProtectResult, String> {
    if !archive.exists() {
        return Err("Archive file not found".to_string());
    }
    let pct = recovery_percent.clamp(3, 50);
    let payload_len = effective_payload_len(archive);
    if payload_len == 0 {
        return Err("Cannot add recovery record to an empty file".to_string());
    }
    if payload_len > 256 * 1024 * 1024 {
        return Err("Recovery record protection currently supports archives up to 256 MB".to_string());
    }

    let mut payload = vec![0u8; payload_len as usize];
    {
        let mut f = File::open(archive).map_err(|e| e.to_string())?;
        f.read_exact(&mut payload).map_err(|e| e.to_string())?;
    }

    let payload_sha256 = {
        let mut h = Sha256::new();
        h.update(&payload);
        format!("{:x}", h.finalize())
    };

    let data_shards: usize = 16;
    let parity_shards: usize = (((data_shards as f64) * (pct as f64) / 100.0).ceil() as usize).clamp(1, 16);
    let shard_size = ((payload.len() + data_shards - 1) / data_shards).max(16);

    let mut shards: Vec<Vec<u8>> = Vec::with_capacity(data_shards + parity_shards);
    let mut data_crcs = Vec::with_capacity(data_shards);
    for i in 0..data_shards {
        let mut shard = vec![0u8; shard_size];
        let start = i * shard_size;
        if start < payload.len() {
            let end = (start + shard_size).min(payload.len());
            shard[..end - start].copy_from_slice(&payload[start..end]);
        }
        data_crcs.push(crc32_of(&shard));
        shards.push(shard);
    }
    for _ in 0..parity_shards {
        shards.push(vec![0u8; shard_size]);
    }

    let rs = ReedSolomon::new(data_shards, parity_shards)
        .map_err(|e| format!("Reed-Solomon init error: {e}"))?;
    rs.encode(&mut shards)
        .map_err(|e| format!("Reed-Solomon encode error: {e}"))?;

    let mut parity_crcs = Vec::with_capacity(parity_shards);
    let mut parity_bytes = Vec::with_capacity(parity_shards * shard_size);
    for p in &shards[data_shards..] {
        parity_crcs.push(crc32_of(p));
        parity_bytes.extend_from_slice(p);
    }

    let header = RecoveryHeader {
        payload_len,
        payload_sha256: payload_sha256.clone(),
        data_shards,
        parity_shards,
        shard_size,
        recovery_percent: pct,
        data_crcs,
        parity_crcs,
    };
    let hdr_json = serde_json::to_vec(&header).map_err(|e| e.to_string())?;

    let is_cinch_ext = archive
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.eq_ignore_ascii_case("cinch"))
        .unwrap_or(false);

    if is_cinch_ext {
        let mut f = OpenOptions::new()
            .write(true)
            .open(archive)
            .map_err(|e| format!("Failed to open archive for writing: {e}"))?;
        f.set_len(payload_len).map_err(|e| e.to_string())?;
        f.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
        let record_len = (4 + hdr_json.len() + parity_bytes.len()) as u64;
        f.write_all(&(hdr_json.len() as u32).to_le_bytes())
            .map_err(|e| e.to_string())?;
        f.write_all(&hdr_json).map_err(|e| e.to_string())?;
        f.write_all(&parity_bytes).map_err(|e| e.to_string())?;
        f.write_all(&record_len.to_le_bytes())
            .map_err(|e| e.to_string())?;
        f.write_all(RECOVERY_MAGIC).map_err(|e| e.to_string())?;
        f.flush().map_err(|e| e.to_string())?;

        Ok(ProtectResult {
            archive_path: archive.to_string_lossy().to_string(),
            recovery_location: archive.to_string_lossy().to_string(),
            embedded: true,
            data_shards,
            parity_shards,
            recovery_percent: pct,
            recovery_bytes: record_len + 16,
            payload_sha256,
        })
    } else {
        let sidecar = recovery_sidecar_path(archive);
        let mut out = File::create(&sidecar)
            .map_err(|e| format!("Failed creating recovery volume: {e}"))?;
        out.write_all(RECOVERY_MAGIC).map_err(|e| e.to_string())?;
        out.write_all(&(hdr_json.len() as u32).to_le_bytes())
            .map_err(|e| e.to_string())?;
        out.write_all(&hdr_json).map_err(|e| e.to_string())?;
        out.write_all(&parity_bytes).map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;

        let total_rec = (12 + hdr_json.len() + parity_bytes.len()) as u64;
        Ok(ProtectResult {
            archive_path: archive.to_string_lossy().to_string(),
            recovery_location: sidecar.to_string_lossy().to_string(),
            embedded: false,
            data_shards,
            parity_shards,
            recovery_percent: pct,
            recovery_bytes: total_rec,
            payload_sha256,
        })
    }
}

pub fn verify_recovery_record(archive: &Path) -> Option<bool> {
    let (hdr, parity_bytes) = load_recovery_parts(archive)?;
    let mut payload = vec![0u8; hdr.payload_len as usize];
    let mut f = File::open(archive).ok()?;
    if f.read_exact(&mut payload).is_err() {
        return Some(false);
    }
    let sha = {
        let mut h = Sha256::new();
        h.update(&payload);
        format!("{:x}", h.finalize())
    };
    if sha != hdr.payload_sha256 {
        return Some(false);
    }
    if parity_bytes.len() != hdr.parity_shards * hdr.shard_size {
        return Some(false);
    }
    for i in 0..hdr.parity_shards {
        let p = &parity_bytes[i * hdr.shard_size..(i + 1) * hdr.shard_size];
        if crc32_of(p) != hdr.parity_crcs[i] {
            return Some(false);
        }
    }
    Some(true)
}

fn load_recovery_parts(archive: &Path) -> Option<(RecoveryHeader, Vec<u8>)> {
    if let Some((_, hdr, parity_offset)) = detect_embedded_recovery(archive) {
        let mut f = File::open(archive).ok()?;
        f.seek(SeekFrom::Start(parity_offset)).ok()?;
        let mut parity = vec![0u8; hdr.parity_shards * hdr.shard_size];
        if f.read_exact(&mut parity).is_ok() {
            return Some((hdr, parity));
        }
    }
    let sidecar = recovery_sidecar_path(archive);
    if sidecar.exists() {
        return read_sidecar_recovery(&sidecar);
    }
    None
}

/// Repairs a damaged archive using Reed-Solomon recovery record if available,
/// otherwise falls back to structural ZIP local-header carving & Central Directory rebuild.
pub fn repair_archive(archive: &Path, output_dir: &Path) -> Result<RepairResult, String> {
    if !archive.exists() {
        return Err("Source archive does not exist".to_string());
    }
    fs::create_dir_all(output_dir).map_err(|e| format!("Failed creating output directory: {e}"))?;

    let fname = archive
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("archive.zip");
    let repaired_path = output_dir.join(format!("rebuilt.{fname}"));
    let mut notes = Vec::new();

    // Strategy 1: Reed-Solomon bit-exact reconstruction
    if let Some((hdr, parity_bytes)) = load_recovery_parts(archive) {
        let raw_file = fs::read(archive).map_err(|e| e.to_string())?;
        let mut shards: Vec<Option<Vec<u8>>> =
            Vec::with_capacity(hdr.data_shards + hdr.parity_shards);
        let mut missing_data = 0usize;

        for i in 0..hdr.data_shards {
            let mut buf = vec![0u8; hdr.shard_size];
            let start = i * hdr.shard_size;
            let payload_end = (hdr.payload_len as usize).min(raw_file.len());
            if start < payload_end {
                let end = (start + hdr.shard_size).min(payload_end);
                buf[..end - start].copy_from_slice(&raw_file[start..end]);
            }
            if crc32_of(&buf) == hdr.data_crcs[i] {
                shards.push(Some(buf));
            } else {
                missing_data += 1;
                shards.push(None);
            }
        }

        let mut missing_parity = 0usize;
        for i in 0..hdr.parity_shards {
            let start = i * hdr.shard_size;
            let end = start + hdr.shard_size;
            if end <= parity_bytes.len() {
                let slice = &parity_bytes[start..end];
                if crc32_of(slice) == hdr.parity_crcs[i] {
                    shards.push(Some(slice.to_vec()));
                } else {
                    missing_parity += 1;
                    shards.push(None);
                }
            } else {
                missing_parity += 1;
                shards.push(None);
            }
        }

        if missing_data + missing_parity <= hdr.parity_shards {
            let rs = ReedSolomon::new(hdr.data_shards, hdr.parity_shards)
                .map_err(|e| format!("RS init error: {e}"))?;
            if rs.reconstruct(&mut shards).is_ok() {
                let mut rebuilt = Vec::with_capacity(hdr.payload_len as usize);
                for shard in shards.iter().take(hdr.data_shards) {
                    if let Some(bytes) = shard {
                        rebuilt.extend_from_slice(bytes);
                    }
                }
                rebuilt.truncate(hdr.payload_len as usize);

                let sha = {
                    let mut h = Sha256::new();
                    h.update(&rebuilt);
                    format!("{:x}", h.finalize())
                };
                let verified = sha == hdr.payload_sha256;
                if verified {
                    fs::write(&repaired_path, &rebuilt).map_err(|e| e.to_string())?;
                    notes.push(format!(
                        "Reed-Solomon GF(2^8) recovered {missing_data} damaged data shard(s) out of {} (max recoverable: {}).",
                        hdr.data_shards, hdr.parity_shards
                    ));
                    notes.push(format!("SHA-256 bit-exact match verified: {sha}"));
                    return Ok(RepairResult {
                        original_path: archive.to_string_lossy().to_string(),
                        repaired_path: repaired_path.to_string_lossy().to_string(),
                        method: "Reed-Solomon Recovery Record".to_string(),
                        shards_reconstructed: missing_data,
                        entries_recovered: 0,
                        entries_skipped: 0,
                        sha256_verified: true,
                        notes,
                    });
                }
            }
        } else {
            notes.push(format!(
                "Damage ({} corrupt shards) exceeds Reed-Solomon parity budget ({}); falling back to structural ZIP carver.",
                missing_data + missing_parity,
                hdr.parity_shards
            ));
        }
    }

    // Strategy 2: Structural ZIP local file header scanner & Central Directory rebuilder
    carve_and_rebuild_zip(archive, &repaired_path, notes)
}

fn carve_and_rebuild_zip(
    archive: &Path,
    repaired_path: &Path,
    mut notes: Vec<String>,
) -> Result<RepairResult, String> {
    let raw = fs::read(archive).map_err(|e| format!("Failed reading damaged archive: {e}"))?;
    let mut out_file =
        File::create(repaired_path).map_err(|e| format!("Failed creating repaired archive: {e}"))?;

    let mut recovered = 0usize;
    let mut skipped = 0usize;

    // Scan for every PK\x03\x04 local file header and reconstruct valid ZIP entries + Central Directory
    let mut cd_entries: Vec<Vec<u8>> = Vec::new();
    let mut out_offset: u32 = 0;
    let mut i = 0usize;

    while i + 30 <= raw.len() {
        if &raw[i..i + 4] != b"PK\x03\x04" {
            i += 1;
            continue;
        }
        let ver_needed = u16::from_le_bytes([raw[i + 4], raw[i + 5]]);
        let flags = u16::from_le_bytes([raw[i + 6], raw[i + 7]]);
        let method = u16::from_le_bytes([raw[i + 8], raw[i + 9]]);
        let mod_time = u16::from_le_bytes([raw[i + 10], raw[i + 11]]);
        let mod_date = u16::from_le_bytes([raw[i + 12], raw[i + 13]]);
        let mut crc = u32::from_le_bytes([raw[i + 14], raw[i + 15], raw[i + 16], raw[i + 17]]);
        let mut comp_sz =
            u32::from_le_bytes([raw[i + 18], raw[i + 19], raw[i + 20], raw[i + 21]]) as usize;
        let mut uncomp_sz =
            u32::from_le_bytes([raw[i + 22], raw[i + 23], raw[i + 24], raw[i + 25]]) as usize;
        let name_len = u16::from_le_bytes([raw[i + 26], raw[i + 27]]) as usize;
        let extra_len = u16::from_le_bytes([raw[i + 28], raw[i + 29]]) as usize;

        let hdr_end = i + 30 + name_len + extra_len;
        if name_len == 0 || name_len > 4096 || hdr_end > raw.len() {
            skipped += 1;
            i += 4;
            continue;
        }
        let name_bytes = &raw[i + 30..i + 30 + name_len];
        let extra_bytes = &raw[i + 30 + name_len..hdr_end];

        // If data descriptor bit is set and comp_sz == 0, locate next PK header
        if (flags & 0x0008) != 0 && comp_sz == 0 {
            let mut scan = hdr_end;
            while scan + 4 <= raw.len() {
                if &raw[scan..scan + 4] == b"PK\x07\x08" && scan + 16 <= raw.len() {
                    crc = u32::from_le_bytes([
                        raw[scan + 4],
                        raw[scan + 5],
                        raw[scan + 6],
                        raw[scan + 7],
                    ]);
                    comp_sz = u32::from_le_bytes([
                        raw[scan + 8],
                        raw[scan + 9],
                        raw[scan + 10],
                        raw[scan + 11],
                    ]) as usize;
                    uncomp_sz = u32::from_le_bytes([
                        raw[scan + 12],
                        raw[scan + 13],
                        raw[scan + 14],
                        raw[scan + 15],
                    ]) as usize;
                    break;
                }
                if &raw[scan..scan + 4] == b"PK\x03\x04" || &raw[scan..scan + 4] == b"PK\x01\x02" {
                    comp_sz = scan - hdr_end;
                    break;
                }
                scan += 1;
            }
        }

        let data_end = hdr_end.saturating_add(comp_sz);
        if data_end > raw.len() {
            skipped += 1;
            i += 4;
            continue;
        }
        let payload_slice = &raw[hdr_end..data_end];

        // Verify stored or deflate payloads where possible
        let mut valid = true;
        if (flags & 0x0001) == 0 {
            if method == 0 {
                if crc != 0 && crc32_of(payload_slice) != crc {
                    valid = false;
                }
            } else if method == 8 {
                let mut dec = flate2::read::DeflateDecoder::new(payload_slice);
                let mut check_buf = Vec::new();
                if dec.read_to_end(&mut check_buf).is_ok() {
                    let calc = crc32_of(&check_buf);
                    if crc != 0 && calc != crc {
                        valid = false;
                    } else if crc == 0 {
                        crc = calc;
                        uncomp_sz = check_buf.len();
                    }
                } else {
                    valid = false;
                }
            }
        }

        if !valid {
            skipped += 1;
            i += 4;
            continue;
        }

        let clean_flags = flags & !0x0008; // strip data descriptor bit since sizes are now known
        let mut lfh = Vec::with_capacity(30 + name_len + extra_len);
        lfh.extend_from_slice(b"PK\x03\x04");
        lfh.extend_from_slice(&ver_needed.to_le_bytes());
        lfh.extend_from_slice(&clean_flags.to_le_bytes());
        lfh.extend_from_slice(&method.to_le_bytes());
        lfh.extend_from_slice(&mod_time.to_le_bytes());
        lfh.extend_from_slice(&mod_date.to_le_bytes());
        lfh.extend_from_slice(&crc.to_le_bytes());
        lfh.extend_from_slice(&(comp_sz as u32).to_le_bytes());
        lfh.extend_from_slice(&(uncomp_sz as u32).to_le_bytes());
        lfh.extend_from_slice(&(name_len as u16).to_le_bytes());
        lfh.extend_from_slice(&(extra_len as u16).to_le_bytes());
        lfh.extend_from_slice(name_bytes);
        lfh.extend_from_slice(extra_bytes);

        out_file.write_all(&lfh).map_err(|e| e.to_string())?;
        out_file
            .write_all(payload_slice)
            .map_err(|e| e.to_string())?;

        // Build Central Directory entry
        let mut cd = Vec::with_capacity(46 + name_len + extra_len);
        cd.extend_from_slice(b"PK\x01\x02");
        cd.extend_from_slice(&20u16.to_le_bytes()); // version made by
        cd.extend_from_slice(&ver_needed.to_le_bytes());
        cd.extend_from_slice(&clean_flags.to_le_bytes());
        cd.extend_from_slice(&method.to_le_bytes());
        cd.extend_from_slice(&mod_time.to_le_bytes());
        cd.extend_from_slice(&mod_date.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&(comp_sz as u32).to_le_bytes());
        cd.extend_from_slice(&(uncomp_sz as u32).to_le_bytes());
        cd.extend_from_slice(&(name_len as u16).to_le_bytes());
        cd.extend_from_slice(&(extra_len as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes()); // comment len
        cd.extend_from_slice(&0u16.to_le_bytes()); // disk start
        cd.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        cd.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        cd.extend_from_slice(&out_offset.to_le_bytes());
        cd.extend_from_slice(name_bytes);
        cd.extend_from_slice(extra_bytes);
        cd_entries.push(cd);

        out_offset = out_offset.saturating_add((lfh.len() + payload_slice.len()) as u32);
        recovered += 1;
        i = data_end;
    }

    let cd_offset = out_offset;
    let mut cd_size: u32 = 0;
    for cd in &cd_entries {
        out_file.write_all(cd).map_err(|e| e.to_string())?;
        cd_size = cd_size.saturating_add(cd.len() as u32);
    }

    // Write End of Central Directory (EOCD)
    let count = cd_entries.len().min(u16::MAX as usize) as u16;
    let mut eocd = Vec::with_capacity(22);
    eocd.extend_from_slice(b"PK\x05\x06");
    eocd.extend_from_slice(&0u16.to_le_bytes());
    eocd.extend_from_slice(&0u16.to_le_bytes());
    eocd.extend_from_slice(&count.to_le_bytes());
    eocd.extend_from_slice(&count.to_le_bytes());
    eocd.extend_from_slice(&cd_size.to_le_bytes());
    eocd.extend_from_slice(&cd_offset.to_le_bytes());
    eocd.extend_from_slice(&0u16.to_le_bytes());
    out_file.write_all(&eocd).map_err(|e| e.to_string())?;
    out_file.flush().map_err(|e| e.to_string())?;

    if recovered == 0 {
        let _ = fs::remove_file(repaired_path);
        return Err("No recoverable ZIP entries found in damaged archive.".to_string());
    }

    notes.push(format!(
        "Structural ZIP carver recovered {recovered} intact entry(s) and rebuilt Central Directory ({skipped} corrupted header(s) skipped)."
    ));

    Ok(RepairResult {
        original_path: archive.to_string_lossy().to_string(),
        repaired_path: repaired_path.to_string_lossy().to_string(),
        method: "Structural ZIP Header Carver & CD Rebuilder".to_string(),
        shards_reconstructed: 0,
        entries_recovered: recovered,
        entries_skipped: skipped,
        sha256_verified: false,
        notes,
    })
}
