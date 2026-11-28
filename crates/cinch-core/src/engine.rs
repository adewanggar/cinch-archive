use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Instant, SystemTime};

use blake2::{Blake2b512, Digest as Blake2Digest};
use bzip2::read::BzDecoder;
use bzip2::write::BzEncoder;
use chrono::{DateTime, Local, TimeZone, Utc};
use crc32fast::Hasher as Crc32;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use lzma_rust2::{XzOptions, XzReader, XzWriter};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipArchive, ZipWriter};

use crate::formats::{detect_format, format_file_type, is_known_archive_extension};
use crate::model::*;
use crate::progress::{
    ProgressEmitter, copy_with_progress, ensure_io_err, read_to_hash_with_progress,
};
use crate::rar_parser::{
    extract_rar_via_unrar, extract_rar_via_unrar_with_progress, find_unrar_binary, parse_rar,
    test_rar_via_unrar,
};
use crate::recovery::{
    detect_recovery_info, effective_payload_len, is_archive_locked,
    protect_archive, verify_recovery_record,
};
use crate::sfx::{build_sfx_from_zip, inspect_sfx_layout};

/// A Seek+Read slice over an arbitrary byte span `[start, start+len)` of a file.
pub struct SliceFileReader {
    file: File,
    start: u64,
    len: u64,
    pos: u64,
}

impl SliceFileReader {
    pub fn new(mut file: File, start: u64, len: u64) -> io::Result<Self> {
        file.seek(SeekFrom::Start(start))?;
        Ok(Self {
            file,
            start,
            len,
            pos: 0,
        })
    }
}

impl Read for SliceFileReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len {
            return Ok(0);
        }
        let max = (self.len - self.pos).min(buf.len() as u64) as usize;
        let n = self.file.read(&mut buf[..max])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SliceFileReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target: i64 = match pos {
            SeekFrom::Start(s) => s as i64,
            SeekFrom::End(e) => self.len as i64 + e,
            SeekFrom::Current(c) => self.pos as i64 + c,
        };
        if target < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Negative seek"));
        }
        let clamped = (target as u64).min(self.len);
        self.file.seek(SeekFrom::Start(self.start + clamped))?;
        self.pos = clamped;
        Ok(self.pos)
    }
}

/// Opens a ZIP, CINCH, or SFX-ZIP archive safely, stripping any SFX stub or recovery trailer.
pub fn open_zip_archive(path: &Path) -> Result<ZipArchive<SliceFileReader>, String> {
    if let Some(layout) = inspect_sfx_layout(path) {
        let f = File::open(path).map_err(|e| format!("Failed opening SFX: {e}"))?;
        let reader = SliceFileReader::new(f, layout.zip_offset, layout.zip_len)
            .map_err(|e| e.to_string())?;
        return ZipArchive::new(reader).map_err(|e| format!("Invalid SFX ZIP payload: {e}"));
    }
    let payload_len = effective_payload_len(path);
    let f = File::open(path).map_err(|e| format!("Failed opening archive: {e}"))?;
    let reader = SliceFileReader::new(f, 0, payload_len).map_err(|e| e.to_string())?;
    ZipArchive::new(reader).map_err(|e| format!("Invalid ZIP archive: {e}"))
}

/// Checks if a path is part 1 of a split multi-volume set (`.part01.zip` or `.001`)
/// and if so returns the list of volume files in sequence.
pub fn detect_split_volumes(path: &Path) -> Option<Vec<PathBuf>> {
    let fname = path.file_name()?.to_str()?;
    let parent = path.parent()?;

    // Pattern 1: name.001, name.002, ...
    if fname.ends_with(".001") {
        let stem = &fname[..fname.len() - 4];
        let mut vols = Vec::new();
        for idx in 1..=999 {
            let cand = parent.join(format!("{stem}.{idx:03}"));
            if cand.exists() {
                vols.push(cand);
            } else {
                break;
            }
        }
        if vols.len() > 1 {
            return Some(vols);
        }
    }

    // Pattern 2: name.part01.ext, name.part02.ext, ...
    if let Some(idx_pos) = fname.to_ascii_lowercase().find(".part01.") {
        let prefix = &fname[..idx_pos];
        let suffix = &fname[idx_pos + 8..];
        let mut vols = Vec::new();
        for idx in 1..=999 {
            let cand = parent.join(format!("{prefix}.part{idx:02}.{suffix}"));
            if cand.exists() {
                vols.push(cand);
            } else {
                break;
            }
        }
        if vols.len() > 1 {
            return Some(vols);
        }
    }
    None
}

/// If `path` is part of a multi-volume split set, joins volumes into a temporary file and returns `(effective_path, Some(temp_path))`.
pub fn materialize_if_split(path: &Path) -> Result<(PathBuf, Option<PathBuf>), String> {
    if let Some(vols) = detect_split_volumes(path) {
        let tmp = std::env::temp_dir().join(format!(
            "cinch_joined_{}.tmp",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let mut out = File::create(&tmp).map_err(|e| format!("Failed creating joined temp: {e}"))?;
        for v in &vols {
            let mut f = File::open(v).map_err(|e| format!("Missing volume {}: {e}", v.display()))?;
            io::copy(&mut f, &mut out).map_err(|e| e.to_string())?;
        }
        out.flush().map_err(|e| e.to_string())?;
        return Ok((tmp.clone(), Some(tmp)));
    }
    Ok((path.to_path_buf(), None))
}

fn format_systime(st: io::Result<SystemTime>) -> Option<String> {
    st.ok().map(|t| {
        let dt: DateTime<Local> = t.into();
        dt.format("%Y-%m-%d %H:%M:%S").to_string()
    })
}

pub fn sanitize_archive_rel_path(raw: &str, flat: bool) -> Option<PathBuf> {
    let normalized = raw.replace('\\', "/");
    if flat {
        let fname = normalized
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty() && *s != "." && *s != "..")?;
        return Some(PathBuf::from(fname));
    }
    let mut out = PathBuf::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(seg) => out.push(seg),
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

pub fn glob_matches(pattern: &str, text: &str, case_sensitive: bool) -> bool {
    let pat = pattern.trim();
    if pat.is_empty() || pat == "*" || pat == "*.*" {
        return true;
    }
    let (p, t) = if case_sensitive {
        (pat.to_string(), text.to_string())
    } else {
        (pat.to_ascii_lowercase(), text.to_ascii_lowercase())
    };
    let mut regex_s = String::from("^");
    for ch in p.chars() {
        match ch {
            '*' => regex_s.push_str(".*"),
            '?' => regex_s.push('.'),
            c => regex_s.push_str(&regex::escape(&c.to_string())),
        }
    }
    regex_s.push('$');
    regex::Regex::new(&regex_s)
        .map(|re| re.is_match(&t))
        .unwrap_or(false)
}

fn matches_any_pattern(patterns: &[String], rel_path: &str) -> bool {
    let name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    patterns
        .iter()
        .filter(|p| !p.trim().is_empty())
        .any(|p| glob_matches(p, name, false) || glob_matches(p, rel_path, false))
}

pub fn list_drives() -> Vec<DriveInfo> {
    let mut drives = Vec::new();
    #[cfg(target_os = "windows")]
    {
        for letter in b'A'..=b'Z' {
            let root = format!("{}:\\", letter as char);
            if Path::new(&root).exists() {
                drives.push(DriveInfo {
                    letter: format!("{}:", letter as char),
                    label: format!("Local Disk ({}:)", letter as char),
                    path: root,
                });
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        drives.push(DriveInfo {
            letter: "/".into(),
            label: "Root".into(),
            path: "/".into(),
        });
    }
    drives
}

pub fn list_folder_children(dir: &Path) -> Vec<FolderTreeNode> {
    let mut nodes = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else {
        return nodes;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('$') {
            continue;
        }
        let has_children = fs::read_dir(&p)
            .ok()
            .map(|mut it| it.any(|c| c.ok().map(|x| x.path().is_dir()).unwrap_or(false)))
            .unwrap_or(false);
        nodes.push(FolderTreeNode {
            name,
            path: p.to_string_lossy().to_string(),
            has_children,
        });
    }
    nodes.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    nodes
}

pub fn list_disk_dir(dir: &Path, show_archives_first: bool) -> Result<DiskListing, String> {
    if !dir.exists() {
        return Err(format!("Directory does not exist: {}", dir.display()));
    }
    let rd = fs::read_dir(dir).map_err(|e| format!("Cannot read directory: {e}"))?;
    let mut entries = Vec::new();
    let mut total_files = 0usize;
    let mut total_folders = 0usize;
    let mut total_size = 0u64;

    for item in rd.flatten() {
        let path = item.path();
        let meta = match item.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let is_dir = meta.is_dir();
        let name = item.file_name().to_string_lossy().to_string();
        let size = if is_dir { 0 } else { meta.len() };
        let is_archive = !is_dir && is_known_archive_extension(&path);

        if is_dir {
            total_folders += 1;
        } else {
            total_files += 1;
            total_size = total_size.saturating_add(size);
        }

        let mut attrs = String::new();
        if is_dir {
            attrs.push('D');
        }
        if meta.permissions().readonly() {
            attrs.push('R');
        }
        if attrs.is_empty() {
            attrs.push('A');
        }

        entries.push(FileEntry {
            file_type: format_file_type(&name, is_dir),
            name,
            path: path.to_string_lossy().to_string(),
            is_dir,
            size,
            packed_size: size,
            ratio: if is_dir { 0.0 } else { 100.0 },
            modified: format_systime(meta.modified()),
            created: format_systime(meta.created()),
            accessed: format_systime(meta.accessed()),
            attributes: attrs,
            crc32: None,
            blake2: None,
            encrypted: false,
            method: String::new(),
            is_archive,
            comment: None,
        });
    }

    entries.sort_by(|a, b| {
        match (a.is_dir, b.is_dir) {
            (true, false) => return std::cmp::Ordering::Less,
            (false, true) => return std::cmp::Ordering::Greater,
            _ => {}
        }
        if show_archives_first && !a.is_dir && !b.is_dir {
            match (a.is_archive, b.is_archive) {
                (true, false) => return std::cmp::Ordering::Less,
                (false, true) => return std::cmp::Ordering::Greater,
                _ => {}
            }
        }
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    });

    let parent_path = dir.parent().map(|p| p.to_string_lossy().to_string());
    Ok(DiskListing {
        current_path: dir.to_string_lossy().to_string(),
        parent_path,
        entries,
        total_files,
        total_folders,
        total_size,
    })
}

/// Lists all raw entries inside any supported archive format.
pub fn read_all_archive_entries(
    path: &Path,
    password: Option<&str>,
) -> Result<(ArchiveFormat, Vec<FileEntry>, String, bool, bool), String> {
    let (eff_path, tmp_guard) = materialize_if_split(path)?;
    let res = read_all_archive_entries_inner(&eff_path, password);
    if let Some(tmp) = tmp_guard {
        let _ = fs::remove_file(tmp);
    }
    res
}

fn read_all_archive_entries_inner(
    path: &Path,
    password: Option<&str>,
) -> Result<(ArchiveFormat, Vec<FileEntry>, String, bool, bool), String> {
    let fmt = detect_format(path);
    match fmt {
        ArchiveFormat::Zip | ArchiveFormat::Cinch | ArchiveFormat::SfxZip => {
            let mut archive = open_zip_archive(path)?;
            let comment = String::from_utf8_lossy(archive.comment()).to_string();
            let mut entries = Vec::with_capacity(archive.len());
            for i in 0..archive.len() {
                let raw = archive
                    .by_index_raw(i)
                    .map_err(|e| format!("Failed reading ZIP entry #{i}: {e}"))?;
                let full_path = raw
                    .name()
                    .map_err(|e| format!("Invalid entry name in ZIP #{i}: {e}"))?
                    .replace('\\', "/");
                let is_dir = raw.is_dir() || full_path.ends_with('/');
                let clean = full_path.trim_end_matches('/');
                let name = clean.rsplit('/').next().unwrap_or(clean).to_string();
                let size = raw.size();
                let packed = raw.compressed_size();
                let ratio = if size > 0 {
                    (packed as f32 / size as f32) * 100.0
                } else {
                    0.0
                };
                let modified = raw.last_modified().map(|dt| {
                    format!(
                        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                        dt.year(),
                        dt.month(),
                        dt.day(),
                        dt.hour(),
                        dt.minute(),
                        dt.second()
                    )
                });
                entries.push(FileEntry {
                    file_type: format_file_type(&name, is_dir),
                    name,
                    path: full_path,
                    is_dir,
                    size,
                    packed_size: packed,
                    ratio,
                    modified,
                    created: None,
                    accessed: None,
                    attributes: if is_dir { "D".into() } else { "A".into() },
                    crc32: if is_dir {
                        None
                    } else {
                        Some(format!("{:08X}", raw.crc32()))
                    },
                    blake2: None,
                    encrypted: raw.encrypted(),
                    method: format!("{:?}", raw.compression()),
                    is_archive: false,
                    comment: if raw.comment().is_empty() {
                        None
                    } else {
                        Some(raw.comment().to_string())
                    },
                });
            }
            Ok((fmt, entries, comment, false, false))
        }
        ArchiveFormat::SevenZ => {
            let pw = match password.filter(|s| !s.is_empty()) {
                Some(p) => sevenz_rust2::Password::from(p),
                None => sevenz_rust2::Password::empty(),
            };
            let reader = sevenz_rust2::ArchiveReader::open(path, pw)
                .map_err(|e| format!("Failed reading 7z archive (password required or corrupt): {e}"))?;
            let arc = reader.archive();
            let solid = arc.is_solid;
            let mut entries = Vec::with_capacity(arc.files.len());
            for entry in &arc.files {
                let full_path = entry.name().replace('\\', "/");
                let is_dir = entry.is_directory();
                let clean = full_path.trim_end_matches('/');
                let name = clean.rsplit('/').next().unwrap_or(clean).to_string();
                let size = entry.size();
                let modified = if entry.has_last_modified_date {
                    Some(format!("{:?}", entry.last_modified_date()))
                } else {
                    None
                };
                entries.push(FileEntry {
                    file_type: format_file_type(&name, is_dir),
                    name,
                    path: full_path,
                    is_dir,
                    size,
                    packed_size: if solid { 0 } else { size },
                    ratio: 0.0,
                    modified,
                    created: None,
                    accessed: None,
                    attributes: if is_dir { "D".into() } else { "A".into() },
                    crc32: if entry.has_crc {
                        Some(format!("{:08X}", entry.crc))
                    } else {
                        None
                    },
                    blake2: None,
                    encrypted: password.map(|s| !s.is_empty()).unwrap_or(false),
                    method: "LZMA2".to_string(),
                    is_archive: false,
                    comment: None,
                });
            }
            Ok((fmt, entries, String::new(), solid, false))
        }
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarBz2
        | ArchiveFormat::TarXz
        | ArchiveFormat::TarZst => {
            let entries = list_tar_stream(path, fmt)?;
            Ok((fmt, entries, String::new(), fmt != ArchiveFormat::Tar, false))
        }
        ArchiveFormat::Gz | ArchiveFormat::Bz2 | ArchiveFormat::Xz | ArchiveFormat::Zst => {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("payload.bin")
                .to_string();
            let packed = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            let entry = FileEntry {
                file_type: format_file_type(&stem, false),
                name: stem.clone(),
                path: stem,
                is_dir: false,
                size: packed,
                packed_size: packed,
                ratio: 100.0,
                modified: format_systime(fs::metadata(path).and_then(|m| m.modified())),
                created: None,
                accessed: None,
                attributes: "A".into(),
                crc32: None,
                blake2: None,
                encrypted: false,
                method: fmt.display_name().to_string(),
                is_archive: false,
                comment: None,
            };
            Ok((fmt, vec![entry], String::new(), false, false))
        }
        ArchiveFormat::Rar4 | ArchiveFormat::Rar5 => {
            let parsed = parse_rar(path)?;
            Ok((
                parsed.format,
                parsed.entries,
                parsed.comment,
                parsed.solid,
                parsed.locked,
            ))
        }
        ArchiveFormat::Cab => {
            let f = File::open(path).map_err(|e| e.to_string())?;
            let cabinet = cab::Cabinet::new(f).map_err(|e| format!("Invalid CAB archive: {e}"))?;
            let mut entries = Vec::new();
            for folder in cabinet.folder_entries() {
                for file in folder.file_entries() {
                    let full_path = file.name().replace('\\', "/");
                    let name = full_path
                        .rsplit('/')
                        .next()
                        .unwrap_or(&full_path)
                        .to_string();
                    entries.push(FileEntry {
                        file_type: format_file_type(&name, false),
                        name,
                        path: full_path,
                        is_dir: false,
                        size: file.uncompressed_size() as u64,
                        packed_size: 0,
                        ratio: 0.0,
                        modified: file.datetime().map(|d| d.to_string()),
                        created: None,
                        accessed: None,
                        attributes: "A".into(),
                        crc32: None,
                        blake2: None,
                        encrypted: false,
                        method: format!("{:?}", folder.compression_type()),
                        is_archive: false,
                        comment: None,
                    });
                }
            }
            Ok((fmt, entries, String::new(), true, false))
        }
        ArchiveFormat::Iso => {
            let f = File::open(path).map_err(|e| e.to_string())?;
            let iso = iso9660::ISO9660::new(f).map_err(|e| format!("Invalid ISO image: {e:?}"))?;
            let mut entries = Vec::new();
            walk_iso_dir(&iso.root, "", &mut entries);
            Ok((fmt, entries, String::new(), false, true))
        }
        ArchiveFormat::Unknown => Err(format!(
            "Unsupported or unrecognized archive format: {}",
            path.display()
        )),
    }
}

fn walk_iso_dir<T: iso9660::ISO9660Reader>(
    dir: &iso9660::ISODirectory<T>,
    prefix: &str,
    out: &mut Vec<FileEntry>,
) {
    for item in dir.contents().flatten() {
        match item {
            iso9660::DirectoryEntry::Directory(sub) => {
                let id = sub.identifier.trim().to_string();
                if id.is_empty() || id == "." || id == ".." {
                    continue;
                }
                let full = if prefix.is_empty() {
                    format!("{id}/")
                } else {
                    format!("{prefix}/{id}/")
                };
                out.push(FileEntry {
                    file_type: "File folder".into(),
                    name: id.clone(),
                    path: full.clone(),
                    is_dir: true,
                    size: 0,
                    packed_size: 0,
                    ratio: 0.0,
                    modified: None,
                    created: None,
                    accessed: None,
                    attributes: "DR".into(),
                    crc32: None,
                    blake2: None,
                    encrypted: false,
                    method: "ISO9660".into(),
                    is_archive: false,
                    comment: None,
                });
                walk_iso_dir(&sub, full.trim_end_matches('/'), out);
            }
            iso9660::DirectoryEntry::File(file) => {
                let id = file.identifier.trim().trim_end_matches(";1").to_string();
                let full = if prefix.is_empty() {
                    id.clone()
                } else {
                    format!("{prefix}/{id}")
                };
                let sz = file.size() as u64;
                out.push(FileEntry {
                    file_type: format_file_type(&id, false),
                    name: id,
                    path: full,
                    is_dir: false,
                    size: sz,
                    packed_size: sz,
                    ratio: 100.0,
                    modified: None,
                    created: None,
                    accessed: None,
                    attributes: "R".into(),
                    crc32: None,
                    blake2: None,
                    encrypted: false,
                    method: "ISO9660".into(),
                    is_archive: false,
                    comment: None,
                });
            }
        }
    }
}

fn list_tar_stream(path: &Path, fmt: ArchiveFormat) -> Result<Vec<FileEntry>, String> {
    let f = File::open(path).map_err(|e| e.to_string())?;
    let reader: Box<dyn Read> = match fmt {
        ArchiveFormat::Tar => Box::new(f),
        ArchiveFormat::TarGz => Box::new(GzDecoder::new(f)),
        ArchiveFormat::TarBz2 => Box::new(BzDecoder::new(f)),
        ArchiveFormat::TarXz => Box::new(XzReader::new(f, true)),
        ArchiveFormat::TarZst => Box::new(
            ruzstd::decoding::StreamingDecoder::new(f)
                .map_err(|e| format!("Invalid zstd stream: {e}"))?,
        ),
        _ => return Err("Not a tar format".into()),
    };
    let mut tar = tar::Archive::new(reader);
    let mut out = Vec::new();
    for item in tar.entries().map_err(|e| format!("Invalid TAR archive: {e}"))? {
        let entry = item.map_err(|e| format!("TAR entry error: {e}"))?;
        let full_path = entry
            .path()
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .replace('\\', "/");
        let is_dir = entry.header().entry_type().is_dir() || full_path.ends_with('/');
        let clean = full_path.trim_end_matches('/');
        let name = clean.rsplit('/').next().unwrap_or(clean).to_string();
        let size = entry.header().size().unwrap_or(0);
        let modified = entry.header().mtime().ok().and_then(|ts| {
            Utc.timestamp_opt(ts as i64, 0)
                .single()
                .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
        });
        out.push(FileEntry {
            file_type: format_file_type(&name, is_dir),
            name,
            path: full_path,
            is_dir,
            size,
            packed_size: size,
            ratio: 0.0,
            modified,
            created: None,
            accessed: None,
            attributes: if is_dir { "D".into() } else { "A".into() },
            crc32: None,
            blake2: None,
            encrypted: false,
            method: fmt.display_name().to_string(),
            is_archive: false,
            comment: None,
        });
    }
    Ok(out)
}

/// Lists an archive at a given virtual `subpath` (or flat view with all nested entries).
pub fn list_archive(
    path: &Path,
    password: Option<&str>,
    flat_view: bool,
    subpath: &str,
) -> Result<ArchiveListing, String> {
    let (fmt, all_entries, comment, solid, fmt_locked) = read_all_archive_entries(path, password)?;
    let locked = fmt_locked || is_archive_locked(path);
    let has_recovery_record = detect_recovery_info(path).is_some();
    let is_sfx = fmt == ArchiveFormat::SfxZip || inspect_sfx_layout(path).is_some();

    let total_files = all_entries.iter().filter(|e| !e.is_dir).count();
    let total_folders = all_entries.iter().filter(|e| e.is_dir).count();
    let total_size: u64 = all_entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
    let raw_file_size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let packed_sum: u64 = all_entries
        .iter()
        .filter(|e| !e.is_dir)
        .map(|e| e.packed_size)
        .sum();
    let packed_size = if packed_sum > 0 && !solid {
        packed_sum
    } else {
        raw_file_size
    };
    let ratio = if total_size > 0 {
        (packed_size as f32 / total_size as f32) * 100.0
    } else {
        0.0
    };
    let encrypted = all_entries.iter().any(|e| e.encrypted);

    let visible = if flat_view {
        all_entries
    } else {
        let norm_sub = subpath.replace('\\', "/").trim_matches('/').to_string();
        let prefix = if norm_sub.is_empty() {
            String::new()
        } else {
            format!("{norm_sub}/")
        };

        let mut virtual_dirs: BTreeMap<String, FileEntry> = BTreeMap::new();
        let mut files: Vec<FileEntry> = Vec::new();

        for entry in all_entries {
            let p = entry.path.replace('\\', "/");
            let trimmed = p.trim_start_matches("./").trim_start_matches('/');
            if !prefix.is_empty() && !trimmed.starts_with(&prefix) {
                continue;
            }
            let rest = &trimmed[prefix.len()..];
            let rest_clean = rest.trim_end_matches('/');
            if rest_clean.is_empty() {
                continue;
            }
            if let Some(slash_idx) = rest_clean.find('/') {
                let dir_name = &rest_clean[..slash_idx];
                let dir_full = format!("{prefix}{dir_name}/");
                virtual_dirs.entry(dir_name.to_string()).or_insert_with(|| FileEntry {
                    name: dir_name.to_string(),
                    path: dir_full,
                    is_dir: true,
                    size: 0,
                    packed_size: 0,
                    ratio: 0.0,
                    file_type: "File folder".to_string(),
                    modified: entry.modified.clone(),
                    created: None,
                    accessed: None,
                    attributes: "D".to_string(),
                    crc32: None,
                    blake2: None,
                    encrypted: false,
                    method: String::new(),
                    is_archive: false,
                    comment: None,
                });
            } else if entry.is_dir {
                virtual_dirs
                    .entry(rest_clean.to_string())
                    .or_insert_with(|| FileEntry {
                        name: rest_clean.to_string(),
                        ..entry
                    });
            } else {
                files.push(FileEntry {
                    name: rest_clean.to_string(),
                    ..entry
                });
            }
        }

        let mut out: Vec<FileEntry> = virtual_dirs.into_values().collect();
        files.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
        out.extend(files);
        out
    };

    Ok(ArchiveListing {
        archive_path: path.to_string_lossy().to_string(),
        format: fmt,
        format_label: fmt.display_name().to_string(),
        subpath: subpath.to_string(),
        flat_view,
        entries: visible,
        total_files,
        total_folders,
        total_size,
        packed_size,
        ratio,
        comment,
        encrypted,
        locked,
        solid,
        has_recovery_record,
        is_sfx,
        unrar_available: find_unrar_binary().is_some(),
    })
}

pub fn inspect_archive_info(path: &Path, password: Option<&str>) -> Result<ArchiveInfo, String> {
    let listing = list_archive(path, password, true, "")?;
    let file_size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let sfx_module_size = inspect_sfx_layout(path).map(|l| l.stub_size).unwrap_or(0);
    let rec = detect_recovery_info(path);
    let volume_info = if let Some(vols) = detect_split_volumes(path) {
        format!("Multi-volume set ({} parts)", vols.len())
    } else {
        "Single volume".to_string()
    };

    let (blake2_digest, sha256_digest) = compute_file_digests(path).unwrap_or_default();

    let encryption_type = if listing.encrypted {
        match listing.format {
            ArchiveFormat::SevenZ => "AES-256 (7z)".into(),
            ArchiveFormat::Rar5 => "AES-256 (RAR5)".into(),
            ArchiveFormat::Rar4 => "AES-128 (RAR4)".into(),
            _ => "AES-256 / ZipCrypto".into(),
        }
    } else {
        "None".into()
    };

    Ok(ArchiveInfo {
        path: path.to_string_lossy().to_string(),
        format: listing.format,
        format_label: listing.format_label,
        version_to_extract: match listing.format {
            ArchiveFormat::Zip | ArchiveFormat::Cinch => "ZIP 2.0 / 6.3 (AES)".into(),
            ArchiveFormat::SevenZ => "7z 0.4 (LZMA2)".into(),
            ArchiveFormat::Rar5 => "RAR 5.0".into(),
            ArchiveFormat::Rar4 => "RAR 2.9 / 4.x".into(),
            ArchiveFormat::SfxZip => "Cinch SFX 1.0 (Win64)".into(),
            _ => listing.format.display_name().into(),
        },
        host_os: "Windows x64".into(),
        total_folders: listing.total_folders,
        total_files: listing.total_files,
        total_size: listing.total_size,
        packed_size: listing.packed_size,
        archive_file_size: file_size,
        ratio: listing.ratio,
        sfx_module_size,
        comment: listing.comment,
        encrypted: listing.encrypted,
        encryption_type,
        solid: listing.solid,
        locked: listing.locked,
        has_recovery_record: rec.is_some(),
        recovery_percent: rec.map(|(h, _)| h.recovery_percent).unwrap_or(0),
        volume_info,
        blake2_digest,
        sha256_digest,
    })
}

pub fn compute_file_digests(path: &Path) -> io::Result<(String, String)> {
    let mut f = File::open(path)?;
    let mut b2 = Blake2b512::new();
    let mut s2 = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        b2.update(&buf[..n]);
        s2.update(&buf[..n]);
    }
    let b2_hex: String = b2.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let s2_hex = format!("{:x}", s2.finalize());
    Ok((b2_hex[..32].to_string(), s2_hex))
}

fn collect_input_files(
    source_paths: &[String],
    base_dir: Option<&str>,
    exclude_patterns: &[String],
) -> Result<Vec<(PathBuf, String, bool)>, String> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    for raw_src in source_paths {
        let src = PathBuf::from(raw_src);
        if !src.exists() {
            return Err(format!("Source path does not exist: {}", src.display()));
        }
        let anchor = base_dir
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| src.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));

        if src.is_file() {
            let rel = src
                .strip_prefix(&anchor)
                .unwrap_or(&src)
                .to_string_lossy()
                .replace('\\', "/");
            if !matches_any_pattern(exclude_patterns, &rel) && seen.insert(rel.clone()) {
                items.push((src, rel, false));
            }
        } else if src.is_dir() {
            for entry in WalkDir::new(&src).into_iter().flatten() {
                let p = entry.path().to_path_buf();
                let rel = p
                    .strip_prefix(&anchor)
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .replace('\\', "/");
                if rel.is_empty() || matches_any_pattern(exclude_patterns, &rel) {
                    continue;
                }
                let is_dir = p.is_dir();
                let key = if is_dir {
                    format!("{rel}/")
                } else {
                    rel.clone()
                };
                if seen.insert(key.clone()) {
                    items.push((p, key, is_dir));
                }
            }
        }
    }
    Ok(items)
}

pub fn create_archive(opts: &CreateArchiveOptions) -> Result<CreateArchiveResult, String> {
    let mut noop = |_ev: ProgressEvent| {};
    create_archive_with_progress(opts, "cli".to_string(), ProgressControl::new(), &mut noop)
}

pub fn create_archive_with_progress(
    opts: &CreateArchiveOptions,
    op_id: String,
    control: ProgressControl,
    on_progress: &mut dyn FnMut(ProgressEvent),
) -> Result<CreateArchiveResult, String> {
    let start = Instant::now();
    let mut warnings = Vec::new();

    if opts.source_paths.is_empty() {
        return Err("No source files or folders selected.".to_string());
    }

    // Handle "Put each file to separate archive" mode
    if opts.separate_archives && opts.source_paths.len() > 1 {
        let out_parent = Path::new(&opts.output_path)
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let ext = opts.format.extension();
        let mut all_outs = Vec::new();
        let mut total_in = 0u64;
        let mut total_out = 0u64;
        let mut files_added = 0usize;
        for src in &opts.source_paths {
            control.check_pause_or_cancel()?;
            let stem = Path::new(src)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("archive");
            let mut single = opts.clone();
            single.separate_archives = false;
            single.source_paths = vec![src.clone()];
            single.output_path = out_parent
                .join(format!("{stem}.{ext}"))
                .to_string_lossy()
                .to_string();
            let r = create_archive_with_progress(&single, op_id.clone(), control.clone(), on_progress)?;
            all_outs.extend(r.output_paths);
            total_in += r.total_input_bytes;
            total_out += r.output_bytes;
            files_added += r.files_added;
            warnings.extend(r.warnings);
        }
        let ratio = if total_in > 0 {
            (total_out as f32 / total_in as f32) * 100.0
        } else {
            0.0
        };
        return Ok(CreateArchiveResult {
            output_paths: all_outs,
            files_added,
            total_input_bytes: total_in,
            output_bytes: total_out,
            ratio,
            elapsed_ms: start.elapsed().as_millis() as u64,
            tested_ok: None,
            recovery_path: None,
            warnings,
        });
    }

    let out_path = PathBuf::from(&opts.output_path);
    if out_path.exists() && is_archive_locked(&out_path) {
        return Err("Target archive is locked and cannot be modified.".to_string());
    }
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating destination folder: {e}"))?;
        }
    }

    let items = collect_input_files(
        &opts.source_paths,
        opts.base_dir.as_deref(),
        &opts.exclude_patterns,
    )?;
    if items.is_empty() {
        return Err("No matching files found to archive after filters.".to_string());
    }

    let total_input_bytes: u64 = items
        .iter()
        .filter(|(_, _, is_dir)| !*is_dir)
        .map(|(p, _, _)| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
        .sum();
    let files_added = items.iter().filter(|(_, _, d)| !*d).count();

    let archive_name = out_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("archive")
        .to_string();
    let mut emitter = ProgressEmitter::new(
        op_id,
        "compressing",
        archive_name,
        files_added,
        total_input_bytes,
        control,
        on_progress,
    );
    emitter.emit(true);

    let effective_format = if opts.create_sfx {
        ArchiveFormat::SfxZip
    } else {
        opts.format
    };

    let build_res = match effective_format {
        ArchiveFormat::Zip | ArchiveFormat::Cinch => {
            create_or_update_zip(&out_path, &items, opts, &mut emitter)
        }
        ArchiveFormat::SfxZip => {
            let tmp_zip = out_path.with_extension("cinch_tmp.zip");
            let r = create_or_update_zip(&tmp_zip, &items, opts, &mut emitter);
            if let Err(e) = r {
                let _ = fs::remove_file(&tmp_zip);
                Err(e)
            } else {
                let cfg = opts.sfx_config.clone().unwrap_or_default();
                let sfx_res = build_sfx_from_zip(&tmp_zip, &out_path, &cfg);
                let _ = fs::remove_file(&tmp_zip);
                sfx_res.map(|_| ())
            }
        }
        ArchiveFormat::SevenZ => create_sevenz(&out_path, &items, opts, &mut emitter),
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarBz2
        | ArchiveFormat::TarXz => {
            create_tar_archive(&out_path, effective_format, &items, opts, &mut emitter)
        }
        _ => Err(format!(
            "Creating {} archives is not supported. Choose ZIP, CINCH, 7Z, TAR.GZ, TAR.BZ2, TAR.XZ, TAR, or SFX.",
            effective_format.display_name()
        )),
    };

    if let Err(err) = build_res {
        let phase = if emitter.control.is_cancelled() {
            "cancelled"
        } else {
            "error"
        };
        emitter.emit_terminal(phase, &err);
        return Err(err);
    }

    // Recovery record protection
    let mut recovery_path = None;
    let rec_pct = if opts.recovery_percent > 0 {
        opts.recovery_percent
    } else if effective_format == ArchiveFormat::Cinch {
        5
    } else {
        0
    };
    if rec_pct > 0 && opts.split_volume_bytes.is_none() {
        emitter.current_file = format!("Encoding {rec_pct}% Reed-Solomon recovery record...");
        emitter.emit(true);
        match protect_archive(&out_path, rec_pct) {
            Ok(pr) => recovery_path = Some(pr.recovery_location),
            Err(e) => warnings.push(format!("Recovery record skipped: {e}")),
        }
    }

    // Optional archive test right after creation
    let tested_ok = if opts.test_after && opts.split_volume_bytes.is_none() {
        emitter.current_file = "Verifying archive integrity...".to_string();
        emitter.emit(true);
        match test_archive(&out_path, opts.password.as_deref()) {
            Ok(tr) => Some(tr.error_count == 0),
            Err(e) => {
                warnings.push(format!("Post-archive test failed: {e}"));
                Some(false)
            }
        }
    } else {
        None
    };

    // Optional lock archive
    if opts.lock_archive && opts.split_volume_bytes.is_none() {
        let _ = crate::recovery::lock_archive(&out_path);
    }

    // Optional split to volumes
    let mut output_paths = vec![out_path.to_string_lossy().to_string()];
    let mut output_bytes = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    if let Some(vol_size) = opts.split_volume_bytes {
        if vol_size >= 65_536 && output_bytes > vol_size && effective_format != ArchiveFormat::SfxZip
        {
            let vols = split_file_into_volumes(&out_path, vol_size)?;
            output_bytes = vols
                .iter()
                .map(|p| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
                .sum();
            output_paths = vols
                .into_iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect();
        }
    }

    // Optional delete source files after archiving (only if everything succeeded & tested ok)
    if opts.delete_after && tested_ok != Some(false) {
        for raw_src in &opts.source_paths {
            let p = Path::new(raw_src);
            if p.is_file() {
                let _ = fs::remove_file(p);
            } else if p.is_dir() {
                let _ = fs::remove_dir_all(p);
            }
        }
    }

    let ratio = if total_input_bytes > 0 {
        (output_bytes as f32 / total_input_bytes as f32) * 100.0
    } else {
        0.0
    };

    emitter.emit_terminal("done", "Completed");

    Ok(CreateArchiveResult {
        output_paths,
        files_added,
        total_input_bytes,
        output_bytes,
        ratio,
        elapsed_ms: start.elapsed().as_millis() as u64,
        tested_ok,
        recovery_path,
        warnings,
    })
}

fn split_file_into_volumes(archive: &Path, vol_size: u64) -> Result<Vec<PathBuf>, String> {
    let parent = archive.parent().unwrap_or_else(|| Path::new("."));
    let stem = archive
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("archive");
    let ext = archive
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("zip");

    let mut src = File::open(archive).map_err(|e| e.to_string())?;
    let mut part_idx = 1usize;
    let mut parts = Vec::new();
    let mut buf = vec![0u8; 65536];

    loop {
        let mut written = 0u64;
        let part_path = parent.join(format!("{stem}.part{part_idx:02}.{ext}"));
        let mut out: Option<File> = None;

        while written < vol_size {
            let to_read = (vol_size - written).min(buf.len() as u64) as usize;
            let n = src.read(&mut buf[..to_read]).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            if out.is_none() {
                out = Some(File::create(&part_path).map_err(|e| e.to_string())?);
            }
            out.as_mut()
                .unwrap()
                .write_all(&buf[..n])
                .map_err(|e| e.to_string())?;
            written += n as u64;
        }
        if written == 0 {
            break;
        }
        parts.push(part_path);
        part_idx += 1;
    }
    drop(src);
    let _ = fs::remove_file(archive);
    Ok(parts)
}

fn create_or_update_zip(
    out_path: &Path,
    items: &[(PathBuf, String, bool)],
    opts: &CreateArchiveOptions,
    emitter: &mut ProgressEmitter<'_>,
) -> Result<(), String> {
    let existing_zip = out_path.exists()
        && matches!(
            opts.update_mode,
            UpdateMode::AddAndReplace | UpdateMode::AddAndUpdate | UpdateMode::FreshenOnly
        );

    let tmp_path = out_path.with_extension("cinch_write_tmp");
    let out_file = File::create(&tmp_path).map_err(|e| format!("Cannot create output file: {e}"))?;
    let mut writer = ZipWriter::new(out_file);

    if let Some(ref cmt) = opts.comment {
        if !cmt.is_empty() {
            let _ = writer.set_comment(cmt.clone());
        }
    }

    let incoming_names: HashSet<String> = items.iter().map(|(_, rel, _)| rel.clone()).collect();
    let mut existing_names: HashSet<String> = HashSet::new();

    if existing_zip {
        if let Ok(mut old_arc) = open_zip_archive(out_path) {
            if opts.comment.as_deref().unwrap_or("").is_empty() && !old_arc.comment().is_empty() {
                let _ = writer.set_comment(String::from_utf8_lossy(old_arc.comment()).to_string());
            }
            for i in 0..old_arc.len() {
                if let Ok(raw) = old_arc.by_index_raw(i) {
                    let name = raw.name().unwrap_or_default().replace('\\', "/");
                    existing_names.insert(name.clone());
                    if !incoming_names.contains(&name) {
                        let _ = writer.raw_copy_file(raw);
                    }
                }
            }
        }
    }

    let base_method = match (opts.compression_level, opts.zip_method) {
        (CompressionLevel::Store, _) | (_, ZipMethod::Store) => CompressionMethod::Stored,
        (_, ZipMethod::Deflate) => CompressionMethod::Deflated,
        (_, ZipMethod::BZip2) => CompressionMethod::Bzip2,
        (_, ZipMethod::Lzma) => CompressionMethod::Lzma,
        (_, ZipMethod::Xz) => CompressionMethod::Xz,
    };

    for (src_path, rel_path, is_dir) in items {
        emitter.check()?;
        if opts.update_mode == UpdateMode::FreshenOnly
            && existing_zip
            && !existing_names.contains(rel_path)
        {
            continue;
        }
        let store_only = matches_any_pattern(&opts.store_only_patterns, rel_path);
        let method = if store_only || *is_dir {
            CompressionMethod::Stored
        } else {
            base_method
        };

        let mut file_opts = SimpleFileOptions::default().compression_method(method);
        if method == CompressionMethod::Deflated || method == CompressionMethod::Bzip2 {
            file_opts = file_opts.compression_level(Some(opts.compression_level.deflate_level()));
        }
        if let Some(ref pw) = opts.password {
            if !pw.is_empty() && !*is_dir {
                file_opts = file_opts.with_aes_encryption(AesMode::Aes256, pw);
            }
        }

        if *is_dir {
            let dir_name = if rel_path.ends_with('/') {
                rel_path.clone()
            } else {
                format!("{rel_path}/")
            };
            writer
                .add_directory(dir_name, file_opts)
                .map_err(|e| format!("Failed adding dir {rel_path}: {e}"))?;
        } else {
            let fsize = fs::metadata(src_path).map(|m| m.len()).unwrap_or(0);
            emitter.begin_file(rel_path, fsize)?;
            writer
                .start_file(rel_path, file_opts)
                .map_err(|e| format!("Failed starting file {rel_path}: {e}"))?;
            let mut f =
                File::open(src_path).map_err(|e| format!("Failed reading {}: {e}", src_path.display()))?;
            if let Err(e) = copy_with_progress(&mut f, &mut writer, emitter) {
                drop(writer);
                let _ = fs::remove_file(&tmp_path);
                return Err(e);
            }
            emitter.finish_file();
        }
    }

    writer
        .finish()
        .map_err(|e| format!("Failed finalizing ZIP archive: {e}"))?;
    fs::rename(&tmp_path, out_path).or_else(|_| {
        fs::copy(&tmp_path, out_path).map_err(|e| e.to_string())?;
        let _ = fs::remove_file(&tmp_path);
        Ok::<(), String>(())
    })?;
    Ok(())
}

fn create_sevenz(
    out_path: &Path,
    items: &[(PathBuf, String, bool)],
    opts: &CreateArchiveOptions,
    emitter: &mut ProgressEmitter<'_>,
) -> Result<(), String> {
    let mut writer = sevenz_rust2::ArchiveWriter::create(out_path)
        .map_err(|e| format!("Failed creating 7z archive: {e}"))?;

    if let Some(ref pw) = opts.password {
        if !pw.is_empty() {
            let mut methods = vec![sevenz_rust2::encoder_options::AesEncoderOptions::new(
                sevenz_rust2::Password::from(pw.as_str()),
            )
            .into()];
            methods.push(
                sevenz_rust2::encoder_options::Lzma2Options::from_level(
                    opts.compression_level.lzma_preset(),
                )
                .into(),
            );
            writer.set_content_methods(methods);
            writer.set_encrypt_header(opts.encrypt_headers);
        }
    } else if opts.compression_level == CompressionLevel::Store {
        writer.set_content_methods(vec![
            sevenz_rust2::encoder_options::Lzma2Options::from_level(0).into(),
        ]);
    } else {
        writer.set_content_methods(vec![
            sevenz_rust2::encoder_options::Lzma2Options::from_level(
                opts.compression_level.lzma_preset(),
            )
            .into(),
        ]);
    }

    for (src_path, rel_path, is_dir) in items {
        emitter.check()?;
        let entry = sevenz_rust2::ArchiveEntry::from_path(src_path, rel_path.clone());
        if *is_dir {
            writer
                .push_archive_entry::<&[u8]>(entry, None)
                .map_err(|e| format!("7z dir error ({rel_path}): {e}"))?;
        } else {
            let fsize = fs::metadata(src_path).map(|m| m.len()).unwrap_or(0);
            emitter.begin_file(rel_path, fsize)?;
            let f = File::open(src_path).map_err(|e| e.to_string())?;
            writer
                .push_archive_entry(entry, Some(f))
                .map_err(|e| format!("7z write error ({rel_path}): {e}"))?;
            emitter.add_bytes(fsize)?;
            emitter.finish_file();
        }
    }

    writer
        .finish()
        .map_err(|e| format!("Failed finalizing 7z archive: {e}"))?;
    Ok(())
}

fn create_tar_archive(
    out_path: &Path,
    fmt: ArchiveFormat,
    items: &[(PathBuf, String, bool)],
    opts: &CreateArchiveOptions,
    emitter: &mut ProgressEmitter<'_>,
) -> Result<(), String> {
    let f = File::create(out_path).map_err(|e| format!("Failed creating output file: {e}"))?;
    match fmt {
        ArchiveFormat::Tar => write_tar_entries(f, items, emitter),
        ArchiveFormat::TarGz => {
            let enc = GzEncoder::new(f, opts.compression_level.flate2_level());
            write_tar_entries(enc, items, emitter)
        }
        ArchiveFormat::TarBz2 => {
            let enc = BzEncoder::new(f, opts.compression_level.bzip2_level());
            write_tar_entries(enc, items, emitter)
        }
        ArchiveFormat::TarXz => {
            let xz_opts = XzOptions::with_preset(opts.compression_level.lzma_preset());
            let mut enc = XzWriter::new(f, xz_opts).map_err(|e| format!("XZ init error: {e}"))?;
            {
                let mut builder = tar::Builder::new(&mut enc);
                for (src_path, rel_path, is_dir) in items {
                    emitter.check()?;
                    if *is_dir {
                        let _ = builder.append_dir(rel_path, src_path);
                    } else {
                        let fsize = fs::metadata(src_path).map(|m| m.len()).unwrap_or(0);
                        emitter.begin_file(rel_path, fsize)?;
                        builder
                            .append_path_with_name(src_path, rel_path)
                            .map_err(|e| format!("TAR append error ({rel_path}): {e}"))?;
                        emitter.add_bytes(fsize)?;
                        emitter.finish_file();
                    }
                }
                builder.finish().map_err(|e| e.to_string())?;
            }
            enc.finish().map_err(|e| format!("XZ finish error: {e}"))?;
            Ok(())
        }
        _ => Err("Unsupported TAR variant".into()),
    }
}

fn write_tar_entries<W: Write>(
    writer: W,
    items: &[(PathBuf, String, bool)],
    emitter: &mut ProgressEmitter<'_>,
) -> Result<(), String> {
    let mut builder = tar::Builder::new(writer);
    for (src_path, rel_path, is_dir) in items {
        emitter.check()?;
        if *is_dir {
            let _ = builder.append_dir(rel_path, src_path);
        } else {
            let fsize = fs::metadata(src_path).map(|m| m.len()).unwrap_or(0);
            emitter.begin_file(rel_path, fsize)?;
            builder
                .append_path_with_name(src_path, rel_path)
                .map_err(|e| format!("TAR append error ({rel_path}): {e}"))?;
            emitter.add_bytes(fsize)?;
            emitter.finish_file();
        }
    }
    builder
        .finish()
        .map_err(|e| format!("TAR finalize error: {e}"))?;
    Ok(())
}

fn resolve_extract_target(
    dest_dir: &Path,
    entry_name: &str,
    path_mode: PathMode,
    overwrite_mode: OverwriteMode,
) -> Option<(PathBuf, bool)> {
    let flat = path_mode == PathMode::Flat;
    let rel = sanitize_archive_rel_path(entry_name, flat)?;
    let mut target = dest_dir.join(rel);
    if target.exists() && target.is_file() {
        match overwrite_mode {
            OverwriteMode::Overwrite => {}
            OverwriteMode::Skip => return Some((target, true)),
            OverwriteMode::AutoRename => {
                let stem = target
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("file")
                    .to_string();
                let ext = target
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| format!(".{e}"))
                    .unwrap_or_default();
                let parent = target.parent().unwrap_or(dest_dir).to_path_buf();
                for n in 1..=9999 {
                    let cand = parent.join(format!("{stem} ({n}){ext}"));
                    if !cand.exists() {
                        target = cand;
                        break;
                    }
                }
            }
        }
    }
    Some((target, false))
}

fn entry_selected(entry_path: &str, selected: &[String]) -> bool {
    if selected.is_empty() {
        return true;
    }
    let norm = entry_path.replace('\\', "/");
    let norm_trim = norm.trim_end_matches('/');
    selected.iter().any(|sel| {
        let s = sel.replace('\\', "/");
        let s_trim = s.trim_end_matches('/');
        norm_trim == s_trim || norm_trim.starts_with(&format!("{s_trim}/"))
    })
}

pub fn extract_archive(opts: &ExtractOptions) -> Result<ExtractResult, String> {
    let mut noop = |_ev: ProgressEvent| {};
    extract_archive_with_progress(opts, "cli".to_string(), ProgressControl::new(), &mut noop)
}

pub fn extract_archive_with_progress(
    opts: &ExtractOptions,
    op_id: String,
    control: ProgressControl,
    on_progress: &mut dyn FnMut(ProgressEvent),
) -> Result<ExtractResult, String> {
    let start = Instant::now();
    let src_path = PathBuf::from(&opts.archive_path);
    let dest_dir = PathBuf::from(&opts.dest_dir);
    fs::create_dir_all(&dest_dir).map_err(|e| format!("Cannot create destination folder: {e}"))?;

    let (eff_path, tmp_guard) = materialize_if_split(&src_path)?;
    let archive_name = src_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("archive")
        .to_string();

    // Estimate totals upfront for accurate progress bar % and ETA
    let (est_files, est_bytes) = estimate_extract_totals(&eff_path, opts);
    let mut emitter = ProgressEmitter::new(
        op_id,
        "extracting",
        archive_name,
        est_files,
        est_bytes,
        control,
        on_progress,
    );
    emitter.emit(true);

    let res = extract_archive_inner(&eff_path, &dest_dir, opts, start, &mut emitter);
    if let Some(tmp) = tmp_guard {
        let _ = fs::remove_file(tmp);
    }

    match &res {
        Ok(ok_res) => {
            emitter.emit_terminal("done", "Extraction complete");
            if opts.open_explorer_after {
                let _ = std::process::Command::new("explorer.exe")
                    .arg(&ok_res.dest_dir)
                    .spawn();
            }
            if opts.delete_archive_after {
                let _ = fs::remove_file(&src_path);
            }
        }
        Err(err) => {
            let phase = if emitter.control.is_cancelled() {
                "cancelled"
            } else {
                "error"
            };
            emitter.emit_terminal(phase, err);
        }
    }
    res
}

fn estimate_extract_totals(archive_path: &Path, opts: &ExtractOptions) -> (usize, u64) {
    let fmt = detect_format(archive_path);
    match fmt {
        ArchiveFormat::Zip | ArchiveFormat::Cinch | ArchiveFormat::SfxZip => {
            if let Ok(mut arc) = open_zip_archive(archive_path) {
                let mut files = 0usize;
                let mut bytes = 0u64;
                for i in 0..arc.len() {
                    if let Ok(raw) = arc.by_index_raw(i) {
                        let name = raw.name().unwrap_or_default().to_string();
                        if !raw.is_dir() && entry_selected(&name, &opts.entries) {
                            files += 1;
                            bytes = bytes.saturating_add(raw.size());
                        }
                    }
                }
                return (files.max(1), bytes);
            }
        }
        ArchiveFormat::SevenZ => {
            let pw = match opts.password.as_deref().filter(|s| !s.is_empty()) {
                Some(p) => sevenz_rust2::Password::from(p),
                None => sevenz_rust2::Password::empty(),
            };
            if let Ok(reader) = sevenz_rust2::ArchiveReader::open(archive_path, pw) {
                let mut files = 0usize;
                let mut bytes = 0u64;
                for e in &reader.archive().files {
                    if !e.is_directory() && entry_selected(e.name(), &opts.entries) {
                        files += 1;
                        bytes = bytes.saturating_add(e.size());
                    }
                }
                return (files.max(1), bytes);
            }
        }
        ArchiveFormat::Rar4 | ArchiveFormat::Rar5 => {
            if let Ok(parsed) = parse_rar(archive_path) {
                let files = parsed.entries.iter().filter(|e| !e.is_dir).count();
                let bytes: u64 = parsed.entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
                return (files.max(1), bytes);
            }
        }
        ArchiveFormat::Cab => {
            if let Ok(f) = File::open(archive_path) {
                if let Ok(cab) = cab::Cabinet::new(f) {
                    let mut files = 0usize;
                    let mut bytes = 0u64;
                    for fld in cab.folder_entries() {
                        for fe in fld.file_entries() {
                            files += 1;
                            bytes = bytes.saturating_add(fe.uncompressed_size() as u64);
                        }
                    }
                    return (files.max(1), bytes);
                }
            }
        }
        _ => {}
    }
    let fsize = fs::metadata(archive_path).map(|m| m.len()).unwrap_or(0);
    (1, fsize)
}

fn extract_archive_inner(
    archive_path: &Path,
    dest_dir: &Path,
    opts: &ExtractOptions,
    start: Instant,
    emitter: &mut ProgressEmitter<'_>,
) -> Result<ExtractResult, String> {
    let fmt = detect_format(archive_path);
    let mut files_extracted = 0usize;
    let mut folders_created = 0usize;
    let mut skipped = 0usize;
    let mut bytes_written = 0u64;
    let mut warnings = Vec::new();

    match fmt {
        ArchiveFormat::Zip | ArchiveFormat::Cinch | ArchiveFormat::SfxZip => {
            let mut archive = open_zip_archive(archive_path)?;
            for i in 0..archive.len() {
                emitter.check()?;
                let raw_name = archive
                    .by_index_raw(i)
                    .map_err(|e| e.to_string())?
                    .name()
                    .map_err(|e| e.to_string())?
                    .to_string();
                if !entry_selected(&raw_name, &opts.entries) {
                    continue;
                }
                if matches_any_pattern(&opts.excluded_extensions, &raw_name) {
                    skipped += 1;
                    warnings.push(format!("Blocked by security filter: {raw_name}"));
                    continue;
                }
                let entry_res = if let Some(ref pw) = opts.password.as_deref().filter(|s| !s.is_empty())
                {
                    archive.by_index_decrypt(i, pw.as_bytes())
                } else {
                    archive.by_index(i)
                };
                let mut entry = match entry_res {
                    Ok(e) => e,
                    Err(e) => {
                        if opts.keep_broken {
                            warnings.push(format!("Skipped broken/encrypted entry {raw_name}: {e}"));
                            skipped += 1;
                            continue;
                        }
                        return Err(format!("Failed decrypting/reading {raw_name}: {e}"));
                    }
                };
                let entry_name = entry.name().map_err(|e| e.to_string())?.to_string();
                let entry_size = entry.size();
                let Some((target, should_skip)) = resolve_extract_target(
                    dest_dir,
                    &entry_name,
                    opts.path_mode,
                    opts.overwrite_mode,
                ) else {
                    skipped += 1;
                    warnings.push(format!("Blocked unsafe path: {raw_name}"));
                    continue;
                };
                if should_skip {
                    skipped += 1;
                    emitter.add_bytes(entry_size)?;
                    emitter.finish_file();
                    continue;
                }
                if entry.is_dir() {
                    fs::create_dir_all(&target).map_err(|e| e.to_string())?;
                    folders_created += 1;
                } else {
                    emitter.begin_file(&entry_name, entry_size)?;
                    if let Some(p) = target.parent() {
                        fs::create_dir_all(p).map_err(|e| e.to_string())?;
                    }
                    let mut out = File::create(&target).map_err(|e| e.to_string())?;
                    match copy_with_progress(&mut entry, &mut out, emitter) {
                        Ok(n) => {
                            bytes_written += n;
                            files_extracted += 1;
                            emitter.finish_file();
                        }
                        Err(e) => {
                            if emitter.control.is_cancelled() || !opts.keep_broken {
                                let _ = fs::remove_file(&target);
                                return Err(if emitter.control.is_cancelled() {
                                    e
                                } else {
                                    format!("Extraction error on {raw_name}: {e}")
                                });
                            }
                            warnings.push(format!("Kept partial/broken file {raw_name}: {e}"));
                            files_extracted += 1;
                            emitter.finish_file();
                        }
                    }
                }
            }
        }
        ArchiveFormat::SevenZ => {
            let pw = match opts.password.as_deref().filter(|s| !s.is_empty()) {
                Some(p) => sevenz_rust2::Password::from(p),
                None => sevenz_rust2::Password::empty(),
            };
            let mut reader = sevenz_rust2::ArchiveReader::open(archive_path, pw)
                .map_err(|e| format!("Failed opening 7z archive: {e}"))?;
            reader
                .for_each_entries(|entry, data_reader| {
                    emitter.check().map_err(ensure_io_err)?;
                    let raw_name = entry.name().to_string();
                    if !entry_selected(&raw_name, &opts.entries) {
                        let _ = io::copy(data_reader, &mut io::sink());
                        return Ok(true);
                    }
                    if matches_any_pattern(&opts.excluded_extensions, &raw_name) {
                        skipped += 1;
                        let _ = io::copy(data_reader, &mut io::sink());
                        return Ok(true);
                    }
                    let Some((target, should_skip)) = resolve_extract_target(
                        dest_dir,
                        &raw_name,
                        opts.path_mode,
                        opts.overwrite_mode,
                    ) else {
                        skipped += 1;
                        let _ = io::copy(data_reader, &mut io::sink());
                        return Ok(true);
                    };
                    if should_skip {
                        skipped += 1;
                        let _ = io::copy(data_reader, &mut io::sink());
                        emitter.finish_file();
                        return Ok(true);
                    }
                    if entry.is_directory() {
                        let _ = fs::create_dir_all(&target);
                        folders_created += 1;
                    } else {
                        emitter
                            .begin_file(&raw_name, entry.size())
                            .map_err(ensure_io_err)?;
                        if let Some(p) = target.parent() {
                            let _ = fs::create_dir_all(p);
                        }
                        let mut out = File::create(&target)?;
                        let n = copy_with_progress(data_reader, &mut out, emitter)
                            .map_err(ensure_io_err)?;
                        bytes_written += n;
                        files_extracted += 1;
                        emitter.finish_file();
                    }
                    Ok(true)
                })
                .map_err(|e| format!("7z extraction error: {e}"))?;
        }
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarBz2
        | ArchiveFormat::TarXz
        | ArchiveFormat::TarZst => {
            let f = File::open(archive_path).map_err(|e| e.to_string())?;
            let reader: Box<dyn Read> = match fmt {
                ArchiveFormat::Tar => Box::new(f),
                ArchiveFormat::TarGz => Box::new(GzDecoder::new(f)),
                ArchiveFormat::TarBz2 => Box::new(BzDecoder::new(f)),
                ArchiveFormat::TarXz => Box::new(XzReader::new(f, true)),
                ArchiveFormat::TarZst => Box::new(
                    ruzstd::decoding::StreamingDecoder::new(f)
                        .map_err(|e| format!("Invalid zstd stream: {e}"))?,
                ),
                _ => unreachable!(),
            };
            let mut tar = tar::Archive::new(reader);
            for item in tar.entries().map_err(|e| e.to_string())? {
                emitter.check()?;
                let mut entry = item.map_err(|e| e.to_string())?;
                let raw_name = entry
                    .path()
                    .map_err(|e| e.to_string())?
                    .to_string_lossy()
                    .replace('\\', "/");
                if !entry_selected(&raw_name, &opts.entries) {
                    continue;
                }
                if matches_any_pattern(&opts.excluded_extensions, &raw_name) {
                    skipped += 1;
                    continue;
                }
                let Some((target, should_skip)) = resolve_extract_target(
                    dest_dir,
                    &raw_name,
                    opts.path_mode,
                    opts.overwrite_mode,
                ) else {
                    skipped += 1;
                    continue;
                };
                if should_skip {
                    skipped += 1;
                    continue;
                }
                if entry.header().entry_type().is_dir() {
                    fs::create_dir_all(&target).map_err(|e| e.to_string())?;
                    folders_created += 1;
                } else {
                    let esz = entry.header().size().unwrap_or(0);
                    emitter.begin_file(&raw_name, esz)?;
                    if let Some(p) = target.parent() {
                        fs::create_dir_all(p).map_err(|e| e.to_string())?;
                    }
                    let mut out = File::create(&target).map_err(|e| e.to_string())?;
                    let n = copy_with_progress(&mut entry, &mut out, emitter)?;
                    bytes_written += n;
                    files_extracted += 1;
                    emitter.finish_file();
                }
            }
        }
        ArchiveFormat::Gz | ArchiveFormat::Bz2 | ArchiveFormat::Xz | ArchiveFormat::Zst => {
            let stem = archive_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("extracted.bin");
            let Some((target, should_skip)) =
                resolve_extract_target(dest_dir, stem, PathMode::Flat, opts.overwrite_mode)
            else {
                return Err("Invalid output filename".into());
            };
            if !should_skip {
                emitter.begin_file(stem, emitter.total_bytes)?;
                let f = File::open(archive_path).map_err(|e| e.to_string())?;
                let mut reader: Box<dyn Read> = match fmt {
                    ArchiveFormat::Gz => Box::new(GzDecoder::new(f)),
                    ArchiveFormat::Bz2 => Box::new(BzDecoder::new(f)),
                    ArchiveFormat::Xz => Box::new(XzReader::new(f, true)),
                    ArchiveFormat::Zst => Box::new(
                        ruzstd::decoding::StreamingDecoder::new(f).map_err(|e| e.to_string())?,
                    ),
                    _ => unreachable!(),
                };
                let mut out = File::create(&target).map_err(|e| e.to_string())?;
                bytes_written = copy_with_progress(&mut reader, &mut out, emitter)?;
                files_extracted = 1;
                emitter.finish_file();
            } else {
                skipped = 1;
            }
        }
        ArchiveFormat::Cab => {
            let f = File::open(archive_path).map_err(|e| e.to_string())?;
            let mut cab = cab::Cabinet::new(f).map_err(|e| e.to_string())?;
            let names: Vec<(String, u64)> = cab
                .folder_entries()
                .flat_map(|fld| {
                    fld.file_entries()
                        .map(|fe| (fe.name().to_string(), fe.uncompressed_size() as u64))
                })
                .collect();
            for (raw_name, fsz) in names {
                emitter.check()?;
                if !entry_selected(&raw_name, &opts.entries) {
                    continue;
                }
                let Some((target, should_skip)) = resolve_extract_target(
                    dest_dir,
                    &raw_name,
                    opts.path_mode,
                    opts.overwrite_mode,
                ) else {
                    skipped += 1;
                    continue;
                };
                if should_skip {
                    skipped += 1;
                    continue;
                }
                emitter.begin_file(&raw_name, fsz)?;
                if let Some(p) = target.parent() {
                    fs::create_dir_all(p).map_err(|e| e.to_string())?;
                }
                let mut reader = cab.read_file(&raw_name).map_err(|e| e.to_string())?;
                let mut out = File::create(&target).map_err(|e| e.to_string())?;
                bytes_written += copy_with_progress(&mut reader, &mut out, emitter)?;
                files_extracted += 1;
                emitter.finish_file();
            }
        }
        ArchiveFormat::Iso => {
            let f = File::open(archive_path).map_err(|e| e.to_string())?;
            let iso = iso9660::ISO9660::new(f).map_err(|e| format!("{e:?}"))?;
            extract_iso_dir(
                &iso.root,
                "",
                dest_dir,
                opts,
                &mut files_extracted,
                &mut folders_created,
                &mut skipped,
                &mut bytes_written,
                emitter,
            )?;
        }
        ArchiveFormat::Rar4 | ArchiveFormat::Rar5 => {
            let flat = opts.path_mode == PathMode::Flat;
            let overwrite = opts.overwrite_mode == OverwriteMode::Overwrite;
            let parsed = parse_rar(archive_path).ok();
            let size_map: std::collections::HashMap<String, u64> = parsed
                .as_ref()
                .map(|p| {
                    p.entries
                        .iter()
                        .map(|e| (e.name.to_ascii_lowercase(), e.size))
                        .collect()
                })
                .unwrap_or_default();
            let log = extract_rar_via_unrar_with_progress(
                archive_path,
                dest_dir,
                &opts.entries,
                opts.password.as_deref(),
                flat,
                overwrite,
                |fname| {
                    let base = Path::new(fname)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(fname)
                        .to_ascii_lowercase();
                    let sz = size_map.get(&base).copied().unwrap_or(0);
                    let _ = emitter.begin_file(fname, sz);
                    let _ = emitter.add_bytes(sz);
                    emitter.finish_file();
                },
            )?;
            files_extracted = parsed
                .as_ref()
                .map(|p| p.entries.iter().filter(|e| !e.is_dir).count())
                .unwrap_or(1);
            bytes_written = parsed
                .as_ref()
                .map(|p| p.entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum())
                .unwrap_or(0);
            if !log.trim().is_empty() {
                warnings.push("Extracted RAR stream via host UnRAR helper.".into());
            }
        }
        ArchiveFormat::Unknown => return Err("Unsupported archive format".into()),
    }

    Ok(ExtractResult {
        dest_dir: dest_dir.to_string_lossy().to_string(),
        files_extracted,
        folders_created,
        skipped,
        bytes_written,
        elapsed_ms: start.elapsed().as_millis() as u64,
        warnings,
    })
}

#[allow(clippy::too_many_arguments)]
fn extract_iso_dir<T: iso9660::ISO9660Reader>(
    dir: &iso9660::ISODirectory<T>,
    prefix: &str,
    dest_dir: &Path,
    opts: &ExtractOptions,
    files_extracted: &mut usize,
    folders_created: &mut usize,
    skipped: &mut usize,
    bytes_written: &mut u64,
    emitter: &mut ProgressEmitter<'_>,
) -> Result<(), String> {
    for item in dir.contents().flatten() {
        emitter.check()?;
        match item {
            iso9660::DirectoryEntry::Directory(sub) => {
                let id = sub.identifier.trim().to_string();
                if id.is_empty() || id == "." || id == ".." {
                    continue;
                }
                let full = if prefix.is_empty() {
                    id.clone()
                } else {
                    format!("{prefix}/{id}")
                };
                if opts.path_mode != PathMode::Flat {
                    let _ = fs::create_dir_all(dest_dir.join(&full));
                    *folders_created += 1;
                }
                extract_iso_dir(
                    &sub,
                    &full,
                    dest_dir,
                    opts,
                    files_extracted,
                    folders_created,
                    skipped,
                    bytes_written,
                    emitter,
                )?;
            }
            iso9660::DirectoryEntry::File(file) => {
                let id = file.identifier.trim().trim_end_matches(";1").to_string();
                let full = if prefix.is_empty() {
                    id.clone()
                } else {
                    format!("{prefix}/{id}")
                };
                if !entry_selected(&full, &opts.entries) {
                    continue;
                }
                let Some((target, should_skip)) =
                    resolve_extract_target(dest_dir, &full, opts.path_mode, opts.overwrite_mode)
                else {
                    *skipped += 1;
                    continue;
                };
                if should_skip {
                    *skipped += 1;
                    continue;
                }
                emitter.begin_file(&full, file.size() as u64)?;
                if let Some(p) = target.parent() {
                    fs::create_dir_all(p).map_err(|e| e.to_string())?;
                }
                let mut reader = file.read();
                let mut out = File::create(&target).map_err(|e| e.to_string())?;
                *bytes_written += copy_with_progress(&mut reader, &mut out, emitter)?;
                *files_extracted += 1;
                emitter.finish_file();
            }
        }
    }
    Ok(())
}

pub fn test_archive(path: &Path, password: Option<&str>) -> Result<TestResult, String> {
    let mut noop = |_ev: ProgressEvent| {};
    test_archive_with_progress(path, password, "cli".to_string(), ProgressControl::new(), &mut noop)
}

pub fn test_archive_with_progress(
    path: &Path,
    password: Option<&str>,
    op_id: String,
    control: ProgressControl,
    on_progress: &mut dyn FnMut(ProgressEvent),
) -> Result<TestResult, String> {
    let start = Instant::now();
    let (eff_path, tmp_guard) = materialize_if_split(path)?;
    let fmt = detect_format(&eff_path);
    let mut total_checked = 0usize;
    let mut ok_count = 0usize;
    let mut errors = Vec::new();
    let recovery_verified = verify_recovery_record(path);

    let archive_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("archive")
        .to_string();
    let dummy_opts = ExtractOptions {
        archive_path: path.to_string_lossy().to_string(),
        dest_dir: String::new(),
        entries: vec![],
        password: password.map(|s| s.to_string()),
        overwrite_mode: OverwriteMode::Overwrite,
        path_mode: PathMode::Relative,
        keep_broken: false,
        open_explorer_after: false,
        delete_archive_after: false,
        excluded_extensions: vec![],
    };
    let (est_files, est_bytes) = estimate_extract_totals(&eff_path, &dummy_opts);
    let mut emitter = ProgressEmitter::new(
        op_id,
        "testing",
        archive_name,
        est_files,
        est_bytes,
        control,
        on_progress,
    );
    emitter.emit(true);

    match fmt {
        ArchiveFormat::Zip | ArchiveFormat::Cinch | ArchiveFormat::SfxZip => {
            let mut archive = open_zip_archive(&eff_path)?;
            for i in 0..archive.len() {
                emitter.check()?;
                let name = archive
                    .by_index_raw(i)
                    .ok()
                    .and_then(|r| r.name().ok().map(|s| s.to_string()))
                    .unwrap_or_else(|| format!("entry#{i}"));
                total_checked += 1;
                let entry_res = if let Some(pw) = password.filter(|s| !s.is_empty()) {
                    archive.by_index_decrypt(i, pw.as_bytes())
                } else {
                    archive.by_index(i)
                };
                match entry_res {
                    Ok(mut entry) => {
                        let expected_crc = entry.crc32();
                        let esz = entry.size();
                        emitter.begin_file(&name, esz)?;
                        let mut hasher = Crc32::new();
                        let res = read_to_hash_with_progress(
                            &mut entry,
                            |chunk| hasher.update(chunk),
                            &mut emitter,
                        );
                        if let Err(err) = res {
                            if emitter.control.is_cancelled() {
                                emitter.emit_terminal("cancelled", &err);
                                return Err(err);
                            }
                            errors.push(TestEntryError {
                                entry: name,
                                message: err,
                            });
                        } else if !entry.is_dir() && expected_crc != 0 && hasher.finalize() != expected_crc {
                            errors.push(TestEntryError {
                                entry: name,
                                message: "CRC32 checksum mismatch".into(),
                            });
                        } else {
                            ok_count += 1;
                        }
                        emitter.finish_file();
                    }
                    Err(e) => {
                        errors.push(TestEntryError {
                            entry: name,
                            message: e.to_string(),
                        });
                        emitter.finish_file();
                    }
                }
            }
        }
        ArchiveFormat::SevenZ => {
            let pw = match password.filter(|s| !s.is_empty()) {
                Some(p) => sevenz_rust2::Password::from(p),
                None => sevenz_rust2::Password::empty(),
            };
            let mut reader = sevenz_rust2::ArchiveReader::open(&eff_path, pw)
                .map_err(|e| format!("Failed opening 7z archive: {e}"))?;
            let res = reader.for_each_entries(|entry, data_reader| {
                total_checked += 1;
                match io::copy(data_reader, &mut io::sink()) {
                    Ok(_) => ok_count += 1,
                    Err(e) => errors.push(TestEntryError {
                        entry: entry.name().to_string(),
                        message: e.to_string(),
                    }),
                }
                Ok(true)
            });
            if let Err(e) = res {
                errors.push(TestEntryError {
                    entry: path.display().to_string(),
                    message: e.to_string(),
                });
            }
        }
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarBz2
        | ArchiveFormat::TarXz
        | ArchiveFormat::TarZst => {
            let f = File::open(&eff_path).map_err(|e| e.to_string())?;
            let reader: Box<dyn Read> = match fmt {
                ArchiveFormat::Tar => Box::new(f),
                ArchiveFormat::TarGz => Box::new(GzDecoder::new(f)),
                ArchiveFormat::TarBz2 => Box::new(BzDecoder::new(f)),
                ArchiveFormat::TarXz => Box::new(XzReader::new(f, true)),
                ArchiveFormat::TarZst => Box::new(
                    ruzstd::decoding::StreamingDecoder::new(f).map_err(|e| e.to_string())?,
                ),
                _ => unreachable!(),
            };
            let mut tar = tar::Archive::new(reader);
            for item in tar.entries().map_err(|e| e.to_string())? {
                total_checked += 1;
                match item {
                    Ok(mut entry) => {
                        let name = entry
                            .path()
                            .map(|p| p.to_string_lossy().to_string())
                            .unwrap_or_default();
                        match io::copy(&mut entry, &mut io::sink()) {
                            Ok(_) => ok_count += 1,
                            Err(e) => errors.push(TestEntryError {
                                entry: name,
                                message: e.to_string(),
                            }),
                        }
                    }
                    Err(e) => errors.push(TestEntryError {
                        entry: format!("entry#{total_checked}"),
                        message: e.to_string(),
                    }),
                }
            }
        }
        ArchiveFormat::Gz | ArchiveFormat::Bz2 | ArchiveFormat::Xz | ArchiveFormat::Zst => {
            total_checked = 1;
            let f = File::open(&eff_path).map_err(|e| e.to_string())?;
            let mut reader: Box<dyn Read> = match fmt {
                ArchiveFormat::Gz => Box::new(GzDecoder::new(f)),
                ArchiveFormat::Bz2 => Box::new(BzDecoder::new(f)),
                ArchiveFormat::Xz => Box::new(XzReader::new(f, true)),
                ArchiveFormat::Zst => Box::new(
                    ruzstd::decoding::StreamingDecoder::new(f).map_err(|e| e.to_string())?,
                ),
                _ => unreachable!(),
            };
            match io::copy(&mut reader, &mut io::sink()) {
                Ok(_) => ok_count = 1,
                Err(e) => errors.push(TestEntryError {
                    entry: path.display().to_string(),
                    message: e.to_string(),
                }),
            }
        }
        ArchiveFormat::Rar4 | ArchiveFormat::Rar5 => {
            let parsed = parse_rar(&eff_path)?;
            total_checked = parsed.entries.len().max(1);
            match test_rar_via_unrar(&eff_path, password) {
                Ok((true, _)) => ok_count = total_checked,
                Ok((false, msg)) => errors.push(TestEntryError {
                    entry: path.display().to_string(),
                    message: msg,
                }),
                Err(e) => errors.push(TestEntryError {
                    entry: path.display().to_string(),
                    message: e,
                }),
            }
        }
        ArchiveFormat::Cab => {
            let f = File::open(&eff_path).map_err(|e| e.to_string())?;
            let mut cab = cab::Cabinet::new(f).map_err(|e| e.to_string())?;
            let names: Vec<String> = cab
                .folder_entries()
                .flat_map(|fld| fld.file_entries().map(|fe| fe.name().to_string()))
                .collect();
            for n in names {
                total_checked += 1;
                match cab
                    .read_file(&n)
                    .and_then(|mut r| io::copy(&mut r, &mut io::sink()))
                {
                    Ok(_) => ok_count += 1,
                    Err(e) => errors.push(TestEntryError {
                        entry: n,
                        message: e.to_string(),
                    }),
                }
            }
        }
        ArchiveFormat::Iso => {
            let f = File::open(&eff_path).map_err(|e| e.to_string())?;
            let _iso = iso9660::ISO9660::new(f).map_err(|e| format!("{e:?}"))?;
            total_checked = 1;
            ok_count = 1;
        }
        ArchiveFormat::Unknown => return Err("Unsupported archive format".into()),
    }

    if let Some(tmp) = tmp_guard {
        let _ = fs::remove_file(tmp);
    }

    emitter.emit_terminal("done", "Verification complete");

    Ok(TestResult {
        archive_path: path.to_string_lossy().to_string(),
        format_label: fmt.display_name().to_string(),
        total_checked,
        ok_count,
        error_count: errors.len(),
        errors,
        recovery_verified,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

pub fn delete_entries_in_archive(path: &Path, targets: &[String]) -> Result<usize, String> {
    if is_archive_locked(path) {
        return Err("Archive is locked against modifications.".into());
    }
    let fmt = detect_format(path);
    if !matches!(fmt, ArchiveFormat::Zip | ArchiveFormat::Cinch) {
        return Err("In-place deletion is supported for ZIP and CINCH archives.".into());
    }
    let rec_pct = detect_recovery_info(path).map(|(h, _)| h.recovery_percent);
    let mut old = open_zip_archive(path)?;
    let tmp = path.with_extension("cinch_del_tmp");
    let out_file = File::create(&tmp).map_err(|e| e.to_string())?;
    let mut writer = ZipWriter::new(out_file);
    if !old.comment().is_empty() {
        let _ = writer.set_comment(String::from_utf8_lossy(old.comment()).to_string());
    }

    let mut removed = 0usize;
    for i in 0..old.len() {
        let raw = old.by_index_raw(i).map_err(|e| e.to_string())?;
        let name = raw.name().map_err(|e| e.to_string())?.replace('\\', "/");
        if entry_selected(&name, targets) {
            removed += 1;
            continue;
        }
        writer.raw_copy_file(raw).map_err(|e| e.to_string())?;
    }
    writer.finish().map_err(|e| e.to_string())?;
    drop(old);
    fs::rename(&tmp, path).or_else(|_| {
        fs::copy(&tmp, path).map_err(|e| e.to_string())?;
        let _ = fs::remove_file(&tmp);
        Ok::<(), String>(())
    })?;
    if let Some(pct) = rec_pct {
        let _ = protect_archive(path, pct);
    }
    Ok(removed)
}

pub fn rename_entry_in_archive(path: &Path, old_name: &str, new_name: &str) -> Result<(), String> {
    if is_archive_locked(path) {
        return Err("Archive is locked against modifications.".into());
    }
    let fmt = detect_format(path);
    if !matches!(fmt, ArchiveFormat::Zip | ArchiveFormat::Cinch) {
        return Err("In-place rename is supported for ZIP and CINCH archives.".into());
    }
    let rec_pct = detect_recovery_info(path).map(|(h, _)| h.recovery_percent);
    let mut old = open_zip_archive(path)?;
    let tmp = path.with_extension("cinch_ren_tmp");
    let out_file = File::create(&tmp).map_err(|e| e.to_string())?;
    let mut writer = ZipWriter::new(out_file);
    if !old.comment().is_empty() {
        let _ = writer.set_comment(String::from_utf8_lossy(old.comment()).to_string());
    }

    let norm_old = old_name.replace('\\', "/");
    let norm_new = new_name.replace('\\', "/");
    let mut found = false;
    for i in 0..old.len() {
        let raw = old.by_index_raw(i).map_err(|e| e.to_string())?;
        let cur = raw.name().map_err(|e| e.to_string())?.replace('\\', "/");
        if cur == norm_old {
            found = true;
            writer
                .raw_copy_file_rename(raw, &norm_new)
                .map_err(|e| e.to_string())?;
        } else {
            writer.raw_copy_file(raw).map_err(|e| e.to_string())?;
        }
    }
    if !found {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Entry not found: {old_name}"));
    }
    writer.finish().map_err(|e| e.to_string())?;
    drop(old);
    fs::rename(&tmp, path).or_else(|_| {
        fs::copy(&tmp, path).map_err(|e| e.to_string())?;
        let _ = fs::remove_file(&tmp);
        Ok::<(), String>(())
    })?;
    if let Some(pct) = rec_pct {
        let _ = protect_archive(path, pct);
    }
    Ok(())
}

pub fn set_archive_comment(path: &Path, comment: &str) -> Result<(), String> {
    if is_archive_locked(path) {
        return Err("Archive is locked against modifications.".into());
    }
    let fmt = detect_format(path);
    if !matches!(fmt, ArchiveFormat::Zip | ArchiveFormat::Cinch) {
        return Err("Setting archive comments is supported for ZIP and CINCH archives.".into());
    }
    let rec_pct = detect_recovery_info(path).map(|(h, _)| h.recovery_percent);
    let mut old = open_zip_archive(path)?;
    let tmp = path.with_extension("cinch_cmt_tmp");
    let out_file = File::create(&tmp).map_err(|e| e.to_string())?;
    let mut writer = ZipWriter::new(out_file);
    writer
        .set_comment(comment.to_string())
        .map_err(|e| format!("Failed setting ZIP comment: {e}"))?;
    for i in 0..old.len() {
        let raw = old.by_index_raw(i).map_err(|e| e.to_string())?;
        writer.raw_copy_file(raw).map_err(|e| e.to_string())?;
    }
    writer.finish().map_err(|e| e.to_string())?;
    drop(old);
    fs::rename(&tmp, path).or_else(|_| {
        fs::copy(&tmp, path).map_err(|e| e.to_string())?;
        let _ = fs::remove_file(&tmp);
        Ok::<(), String>(())
    })?;
    if let Some(pct) = rec_pct {
        let _ = protect_archive(path, pct);
    }
    Ok(())
}

/// Reads bytes of an entry inside an archive (up to `max_bytes`) for the built-in viewer or search.
pub fn read_entry_bytes(
    archive_path: &Path,
    entry_path: &str,
    password: Option<&str>,
    max_bytes: usize,
) -> Result<(Vec<u8>, u64, bool), String> {
    let fmt = detect_format(archive_path);
    let norm_target = entry_path.replace('\\', "/");
    match fmt {
        ArchiveFormat::Zip | ArchiveFormat::Cinch | ArchiveFormat::SfxZip => {
            let mut arc = open_zip_archive(archive_path)?;
            for i in 0..arc.len() {
                let raw_name = arc
                    .by_index_raw(i)
                    .map_err(|e| e.to_string())?
                    .name()
                    .map_err(|e| e.to_string())?
                    .replace('\\', "/");
                if raw_name == norm_target {
                    let mut entry = if let Some(pw) = password.filter(|s| !s.is_empty()) {
                        arc.by_index_decrypt(i, pw.as_bytes())
                    } else {
                        arc.by_index(i)
                    }
                    .map_err(|e| format!("Cannot decrypt/open entry: {e}"))?;
                    let full_size = entry.size();
                    let mut buf = Vec::with_capacity((full_size as usize).min(max_bytes));
                    let mut limited = entry.by_ref().take((max_bytes + 1) as u64);
                    limited.read_to_end(&mut buf).map_err(|e| e.to_string())?;
                    let truncated = buf.len() > max_bytes;
                    if truncated {
                        buf.truncate(max_bytes);
                    }
                    return Ok((buf, full_size, truncated));
                }
            }
            Err(format!("Entry not found: {entry_path}"))
        }
        ArchiveFormat::SevenZ => {
            let pw = match password.filter(|s| !s.is_empty()) {
                Some(p) => sevenz_rust2::Password::from(p),
                None => sevenz_rust2::Password::empty(),
            };
            let mut reader = sevenz_rust2::ArchiveReader::open(archive_path, pw)
                .map_err(|e| e.to_string())?;
            let mut found: Option<(Vec<u8>, u64, bool)> = None;
            let _ = reader.for_each_entries(|entry, data_reader| {
                if entry.name().replace('\\', "/") == norm_target {
                    let full_size = entry.size();
                    let mut buf = Vec::new();
                    let mut limited = data_reader.take((max_bytes + 1) as u64);
                    let _ = limited.read_to_end(&mut buf);
                    let truncated = buf.len() > max_bytes;
                    if truncated {
                        buf.truncate(max_bytes);
                    }
                    found = Some((buf, full_size, truncated));
                    return Ok(false);
                }
                let _ = io::copy(data_reader, &mut io::sink());
                Ok(true)
            });
            found.ok_or_else(|| format!("Entry not found: {entry_path}"))
        }
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarBz2
        | ArchiveFormat::TarXz
        | ArchiveFormat::TarZst => {
            let f = File::open(archive_path).map_err(|e| e.to_string())?;
            let reader: Box<dyn Read> = match fmt {
                ArchiveFormat::Tar => Box::new(f),
                ArchiveFormat::TarGz => Box::new(GzDecoder::new(f)),
                ArchiveFormat::TarBz2 => Box::new(BzDecoder::new(f)),
                ArchiveFormat::TarXz => Box::new(XzReader::new(f, true)),
                ArchiveFormat::TarZst => Box::new(
                    ruzstd::decoding::StreamingDecoder::new(f).map_err(|e| e.to_string())?,
                ),
                _ => unreachable!(),
            };
            let mut tar = tar::Archive::new(reader);
            for item in tar.entries().map_err(|e| e.to_string())? {
                let mut entry = item.map_err(|e| e.to_string())?;
                let p = entry
                    .path()
                    .map_err(|e| e.to_string())?
                    .to_string_lossy()
                    .replace('\\', "/");
                if p == norm_target {
                    let full_size = entry.header().size().unwrap_or(0);
                    let mut buf = Vec::new();
                    let mut limited = entry.by_ref().take((max_bytes + 1) as u64);
                    limited.read_to_end(&mut buf).map_err(|e| e.to_string())?;
                    let truncated = buf.len() > max_bytes;
                    if truncated {
                        buf.truncate(max_bytes);
                    }
                    return Ok((buf, full_size, truncated));
                }
            }
            Err(format!("Entry not found: {entry_path}"))
        }
        ArchiveFormat::Gz | ArchiveFormat::Bz2 | ArchiveFormat::Xz | ArchiveFormat::Zst => {
            let f = File::open(archive_path).map_err(|e| e.to_string())?;
            let reader: Box<dyn Read> = match fmt {
                ArchiveFormat::Gz => Box::new(GzDecoder::new(f)),
                ArchiveFormat::Bz2 => Box::new(BzDecoder::new(f)),
                ArchiveFormat::Xz => Box::new(XzReader::new(f, true)),
                ArchiveFormat::Zst => Box::new(
                    ruzstd::decoding::StreamingDecoder::new(f).map_err(|e| e.to_string())?,
                ),
                _ => unreachable!(),
            };
            let mut buf = Vec::new();
            let mut limited = reader.take((max_bytes + 1) as u64);
            limited.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            let truncated = buf.len() > max_bytes;
            let full_size = buf.len() as u64;
            if truncated {
                buf.truncate(max_bytes);
            }
            Ok((buf, full_size, truncated))
        }
        ArchiveFormat::Cab => {
            let f = File::open(archive_path).map_err(|e| e.to_string())?;
            let mut cab = cab::Cabinet::new(f).map_err(|e| e.to_string())?;
            let exact_name = cab
                .folder_entries()
                .flat_map(|fld| fld.file_entries().map(|fe| fe.name().to_string()))
                .find(|n| n.replace('\\', "/") == norm_target)
                .unwrap_or_else(|| entry_path.to_string());
            let r = cab.read_file(&exact_name).map_err(|e| e.to_string())?;
            let mut buf = Vec::new();
            let mut limited = r.take((max_bytes + 1) as u64);
            limited.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            let truncated = buf.len() > max_bytes;
            let full = buf.len() as u64;
            if truncated {
                buf.truncate(max_bytes);
            }
            Ok((buf, full, truncated))
        }
        ArchiveFormat::Rar4 | ArchiveFormat::Rar5 => {
            let tmp = std::env::temp_dir().join(format!(
                "cinch_view_{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
            let res = extract_rar_via_unrar(
                archive_path,
                &tmp,
                &[entry_path.to_string()],
                password,
                true,
                true,
            );
            let read_res = res.and_then(|_| {
                let fname = norm_target.rsplit('/').next().unwrap_or(&norm_target);
                let extracted = tmp.join(fname);
                let data = fs::read(&extracted).map_err(|e| e.to_string())?;
                let full = data.len() as u64;
                let truncated = data.len() > max_bytes;
                Ok((data.into_iter().take(max_bytes).collect(), full, truncated))
            });
            let _ = fs::remove_dir_all(&tmp);
            read_res
        }
        _ => Err("Viewing entries in this format is not supported yet.".into()),
    }
}
