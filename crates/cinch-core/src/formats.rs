use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::model::ArchiveFormat;

const KNOWN_EXTENSIONS: &[&str] = &[
    "zip", "cinch", "7z", "tar", "tgz", "tbz2", "tbz", "txz", "tzst", "gz", "bz2", "xz", "zst",
    "rar", "cab", "iso", "jar", "war", "ear", "apk", "msix", "appx", "epub", "docx", "xlsx",
    "pptx", "xpi", "zipx", "001",
];

pub fn is_known_archive_extension(path: &Path) -> bool {
    let lower = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if lower.ends_with(".tar.gz")
        || lower.ends_with(".tar.bz2")
        || lower.ends_with(".tar.xz")
        || lower.ends_with(".tar.zst")
    {
        return true;
    }
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let ext_l = ext.to_ascii_lowercase();
        if KNOWN_EXTENSIONS.contains(&ext_l.as_str()) {
            return true;
        }
    }
    false
}

pub fn format_from_extension(path: &Path) -> ArchiveFormat {
    let lower = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        return ArchiveFormat::TarGz;
    }
    if lower.ends_with(".tar.bz2") || lower.ends_with(".tbz2") || lower.ends_with(".tbz") {
        return ArchiveFormat::TarBz2;
    }
    if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
        return ArchiveFormat::TarXz;
    }
    if lower.ends_with(".tar.zst") || lower.ends_with(".tzst") {
        return ArchiveFormat::TarZst;
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "cinch" => ArchiveFormat::Cinch,
        "zip" | "jar" | "war" | "ear" | "apk" | "msix" | "appx" | "epub" | "docx" | "xlsx"
        | "pptx" | "xpi" | "zipx" => ArchiveFormat::Zip,
        "7z" => ArchiveFormat::SevenZ,
        "tar" => ArchiveFormat::Tar,
        "gz" => ArchiveFormat::Gz,
        "bz2" => ArchiveFormat::Bz2,
        "xz" => ArchiveFormat::Xz,
        "zst" => ArchiveFormat::Zst,
        "rar" => ArchiveFormat::Rar5,
        "cab" => ArchiveFormat::Cab,
        "iso" => ArchiveFormat::Iso,
        "exe" => ArchiveFormat::SfxZip,
        _ => ArchiveFormat::Unknown,
    }
}

/// Detect archive format from magic bytes first, falling back to extension.
pub fn detect_format(path: &Path) -> ArchiveFormat {
    let ext_fmt = format_from_extension(path);
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return ext_fmt,
    };

    let mut head = [0u8; 32];
    let n = file.read(&mut head).unwrap_or(0);
    if n >= 8 && &head[..8] == b"Rar!\x1a\x07\x01\x00" {
        return ArchiveFormat::Rar5;
    }
    if n >= 7 && &head[..7] == b"Rar!\x1a\x07\x00" {
        return ArchiveFormat::Rar4;
    }
    if n >= 6 && &head[..6] == b"7z\xbc\xaf\x27\x1c" {
        return ArchiveFormat::SevenZ;
    }
    if n >= 4 && &head[..4] == b"MSCF" {
        return ArchiveFormat::Cab;
    }
    if n >= 4 && (&head[..4] == b"PK\x03\x04" || &head[..4] == b"PK\x05\x06") {
        if ext_fmt == ArchiveFormat::Cinch {
            return ArchiveFormat::Cinch;
        }
        return ArchiveFormat::Zip;
    }
    if n >= 2 && head[0] == 0x1F && head[1] == 0x8B {
        if ext_fmt == ArchiveFormat::TarGz {
            return ArchiveFormat::TarGz;
        }
        return ArchiveFormat::Gz;
    }
    if n >= 3 && &head[..3] == b"BZh" {
        if ext_fmt == ArchiveFormat::TarBz2 {
            return ArchiveFormat::TarBz2;
        }
        return ArchiveFormat::Bz2;
    }
    if n >= 6 && &head[..6] == b"\xfd7zXZ\x00" {
        if ext_fmt == ArchiveFormat::TarXz {
            return ArchiveFormat::TarXz;
        }
        return ArchiveFormat::Xz;
    }
    if n >= 4 && head[..4] == [0x28, 0xB5, 0x2F, 0xFD] {
        if ext_fmt == ArchiveFormat::TarZst {
            return ArchiveFormat::TarZst;
        }
        return ArchiveFormat::Zst;
    }

    // Check TAR ustar magic at offset 257
    if file.seek(SeekFrom::Start(257)).is_ok() {
        let mut ustar = [0u8; 5];
        if file.read_exact(&mut ustar).is_ok() && &ustar == b"ustar" {
            return ArchiveFormat::Tar;
        }
    }

    // Check ISO9660 CD001 magic at offset 0x8001
    if file.seek(SeekFrom::Start(0x8001)).is_ok() {
        let mut cd = [0u8; 5];
        if file.read_exact(&mut cd).is_ok() && &cd == b"CD001" {
            return ArchiveFormat::Iso;
        }
    }

    // Check PE SFX executable containing embedded ZIP EOCD
    if n >= 2 && &head[..2] == b"MZ" {
        if find_zip_eocd_tail(&mut file).is_some() {
            return ArchiveFormat::SfxZip;
        }
    }

    ext_fmt
}

/// Scans the last 128 KiB of a file for a ZIP EOCD signature (`PK\x05\x06`).
pub fn find_zip_eocd_tail(file: &mut File) -> Option<u64> {
    let len = file.metadata().ok()?.len();
    let scan_len = len.min(131_072) as usize;
    let start = len - scan_len as u64;
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = vec![0u8; scan_len];
    file.read_exact(&mut buf).ok()?;
    for i in (0..buf.len().saturating_sub(21)).rev() {
        if &buf[i..i + 4] == b"PK\x05\x06" {
            return Some(start + i as u64);
        }
    }
    None
}

pub fn format_file_type(name: &str, is_dir: bool) -> String {
    if is_dir {
        return "File folder".to_string();
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_uppercase();
    if ext.is_empty() {
        "File".to_string()
    } else {
        match ext.as_str() {
            "ZIP" | "CINCH" | "RAR" | "7Z" | "TAR" | "GZ" | "BZ2" | "XZ" | "ZST" | "CAB"
            | "ISO" => format!("{ext} Archive"),
            "EXE" => "Application".to_string(),
            "DLL" => "Application extension".to_string(),
            "TXT" => "Text Document".to_string(),
            "MD" => "Markdown Document".to_string(),
            "PDF" => "PDF Document".to_string(),
            "PNG" | "JPG" | "JPEG" | "GIF" | "WEBP" | "BMP" | "SVG" | "ICO" => {
                format!("{ext} Image")
            }
            "MP3" | "WAV" | "FLAC" | "OGG" => format!("{ext} Audio"),
            "MP4" | "MKV" | "AVI" | "MOV" | "WEBM" => format!("{ext} Video"),
            "RS" | "PY" | "JS" | "TS" | "C" | "CPP" | "H" | "CS" | "GO" | "JAVA" => {
                format!("{ext} Source File")
            }
            "JSON" | "TOML" | "YAML" | "YML" | "XML" | "INI" => format!("{ext} Config"),
            "HTML" | "HTM" | "CSS" => format!("{ext} Web File"),
            _ => format!("{ext} File"),
        }
    }
}
