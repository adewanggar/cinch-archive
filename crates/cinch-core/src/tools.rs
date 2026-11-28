use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use base64::Engine as _;
use crc32fast::Hasher as Crc32;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use rayon::prelude::*;
use walkdir::WalkDir;

use crate::engine::{
    create_archive, extract_archive, glob_matches, list_disk_dir, read_all_archive_entries,
    read_entry_bytes,
};
use crate::formats::is_known_archive_extension;
use crate::model::*;

/// Decodes an archived or disk file for the Cinch built-in Viewer (`Alt+V`).
pub fn view_file(
    archive_path: Option<&Path>,
    entry_or_file_path: &str,
    password: Option<&str>,
    encoding: &str,
) -> Result<ViewerContent, String> {
    let max_bytes: usize = 512 * 1024;
    let (bytes, full_size, truncated) = if let Some(arc) = archive_path {
        read_entry_bytes(arc, entry_or_file_path, password, max_bytes)?
    } else {
        let p = Path::new(entry_or_file_path);
        let full_size = fs::metadata(p).map_err(|e| e.to_string())?.len();
        let mut f = File::open(p).map_err(|e| e.to_string())?;
        let mut buf = Vec::with_capacity((full_size as usize).min(max_bytes));
        std::io::Read::by_ref(&mut f)
            .take((max_bytes + 1) as u64)
            .read_to_end(&mut buf)
            .map_err(|e| e.to_string())?;
        let truncated = buf.len() > max_bytes;
        if truncated {
            buf.truncate(max_bytes);
        }
        (buf, full_size, truncated)
    };

    let name = entry_or_file_path
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(entry_or_file_path)
        .to_string();

    let ext = Path::new(&name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    // Image preview mode unless explicitly requesting hex/text
    if encoding == "auto" {
        let mime = match ext.as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "gif" => Some("image/gif"),
            "webp" => Some("image/webp"),
            "bmp" => Some("image/bmp"),
            "svg" => Some("image/svg+xml"),
            "ico" => Some("image/x-icon"),
            _ => None,
        };
        if let Some(m) = mime {
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            return Ok(ViewerContent {
                entry_name: name,
                size: full_size,
                truncated,
                kind: "image".into(),
                encoding: "image".into(),
                content: format!("data:{m};base64,{b64}"),
                mime: Some(m.into()),
            });
        }
    }

    let is_binary = bytes.iter().take(4096).filter(|&&b| b == 0).count() > 8;
    let effective_enc = if encoding == "auto" {
        if bytes.starts_with(&[0xFF, 0xFE]) {
            "utf16le"
        } else if is_binary {
            "hex"
        } else {
            "utf8"
        }
    } else {
        encoding
    };

    if effective_enc == "hex" {
        let mut out = String::new();
        for (idx, chunk) in bytes.chunks(16).enumerate() {
            out.push_str(&format!("{:08X}  ", idx * 16));
            for i in 0..16 {
                if let Some(b) = chunk.get(i) {
                    out.push_str(&format!("{b:02X} "));
                } else {
                    out.push_str("   ");
                }
                if i == 7 {
                    out.push(' ');
                }
            }
            out.push_str(" |");
            for &b in chunk {
                if (32..=126).contains(&b) {
                    out.push(b as char);
                } else {
                    out.push('.');
                }
            }
            out.push_str("|\n");
        }
        return Ok(ViewerContent {
            entry_name: name,
            size: full_size,
            truncated,
            kind: "hex".into(),
            encoding: "hex".into(),
            content: out,
            mime: None,
        });
    }

    let text = match effective_enc {
        "utf16le" => {
            let start = if bytes.starts_with(&[0xFF, 0xFE]) { 2 } else { 0 };
            let words: Vec<u16> = bytes[start..]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&words)
        }
        "win1252" => bytes.iter().map(|&b| b as char).collect(),
        "dos" => bytes
            .iter()
            .map(|&b| if b < 128 { b as char } else { '?' })
            .collect(),
        _ => String::from_utf8_lossy(&bytes).to_string(),
    };

    Ok(ViewerContent {
        entry_name: name,
        size: full_size,
        truncated,
        kind: "text".into(),
        encoding: effective_enc.to_string(),
        content: text,
        mime: None,
    })
}

/// Batch converts archives between formats (matching WinRAR's `CONVERTARC` dialog).
pub fn convert_archives(opts: &ConvertOptions) -> Result<ConvertResult, String> {
    let start = Instant::now();
    let mut items = Vec::new();
    let mut succeeded = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;

    for src in &opts.archive_paths {
        let src_path = PathBuf::from(src);
        let original_bytes = fs::metadata(&src_path).map(|m| m.len()).unwrap_or(0);

        // Check encryption skip
        if opts.skip_encrypted {
            if let Ok((_, entries, _, _, _)) =
                read_all_archive_entries(&src_path, opts.password.as_deref())
            {
                if entries.iter().any(|e| e.encrypted) {
                    skipped += 1;
                    items.push(ConvertItemResult {
                        source_path: src.clone(),
                        output_path: None,
                        status: "Skipped (encrypted)".into(),
                        original_bytes,
                        converted_bytes: 0,
                    });
                    continue;
                }
            }
        }

        let tmp_dir = std::env::temp_dir().join(format!(
            "cinch_conv_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::create_dir_all(&tmp_dir);

        let ext_res = extract_archive(&ExtractOptions {
            archive_path: src.clone(),
            dest_dir: tmp_dir.to_string_lossy().to_string(),
            entries: vec![],
            password: opts.password.clone(),
            overwrite_mode: OverwriteMode::Overwrite,
            path_mode: PathMode::Relative,
            keep_broken: false,
            open_explorer_after: false,
            delete_archive_after: false,
            excluded_extensions: vec![],
        });

        if let Err(e) = ext_res {
            let _ = fs::remove_dir_all(&tmp_dir);
            failed += 1;
            items.push(ConvertItemResult {
                source_path: src.clone(),
                output_path: None,
                status: format!("Extract failed: {e}"),
                original_bytes,
                converted_bytes: 0,
            });
            continue;
        }

        let dest_folder = opts
            .dest_dir
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| src_path.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        let stem = src_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("converted");
        let mut out_path = dest_folder.join(format!("{stem}.{}", opts.target_format.extension()));
        if out_path == src_path {
            out_path =
                dest_folder.join(format!("{stem}_converted.{}", opts.target_format.extension()));
        }

        let children: Vec<String> = fs::read_dir(&tmp_dir)
            .ok()
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path().to_string_lossy().to_string())
                    .collect()
            })
            .unwrap_or_default();

        let create_res = create_archive(&CreateArchiveOptions {
            output_path: out_path.to_string_lossy().to_string(),
            source_paths: children,
            base_dir: Some(tmp_dir.to_string_lossy().to_string()),
            format: opts.target_format,
            compression_level: opts.compression_level,
            zip_method: opts.zip_method,
            password: opts.password.clone(),
            encrypt_headers: false,
            solid: opts.target_format == ArchiveFormat::SevenZ,
            create_sfx: opts.target_format == ArchiveFormat::SfxZip,
            sfx_config: None,
            recovery_percent: 0,
            lock_archive: false,
            test_after: false,
            delete_after: false,
            split_volume_bytes: None,
            comment: None,
            update_mode: UpdateMode::AddAndReplace,
            exclude_patterns: vec![],
            store_only_patterns: vec![],
            separate_archives: false,
        });
        let _ = fs::remove_dir_all(&tmp_dir);

        match create_res {
            Ok(cr) => {
                if let Some(min_ratio) = opts.lowest_allowed_ratio {
                    if original_bytes > 0 {
                        let savings_pct =
                            (1.0 - (cr.output_bytes as f32 / original_bytes as f32)) * 100.0;
                        if savings_pct < min_ratio {
                            let _ = fs::remove_file(&out_path);
                            skipped += 1;
                            items.push(ConvertItemResult {
                                source_path: src.clone(),
                                output_path: None,
                                status: format!(
                                    "Skipped (savings {savings_pct:.1}% < {min_ratio:.1}%)"
                                ),
                                original_bytes,
                                converted_bytes: cr.output_bytes,
                            });
                            continue;
                        }
                    }
                }
                if opts.delete_originals && out_path != src_path {
                    let _ = fs::remove_file(&src_path);
                }
                succeeded += 1;
                items.push(ConvertItemResult {
                    source_path: src.clone(),
                    output_path: Some(out_path.to_string_lossy().to_string()),
                    status: "Converted".into(),
                    original_bytes,
                    converted_bytes: cr.output_bytes,
                });
            }
            Err(e) => {
                failed += 1;
                items.push(ConvertItemResult {
                    source_path: src.clone(),
                    output_path: None,
                    status: format!("Repack failed: {e}"),
                    original_bytes,
                    converted_bytes: 0,
                });
            }
        }
    }

    Ok(ConvertResult {
        items,
        succeeded,
        skipped,
        failed,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

fn parse_hex_needle(hex_str: &str) -> Option<Vec<u8>> {
    let cleaned: String = hex_str
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect();
    if cleaned.len() < 2 || cleaned.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(cleaned.len() / 2);
    for i in (0..cleaned.len()).step_by(2) {
        out.push(u8::from_str_radix(&cleaned[i..i + 2], 16).ok()?);
    }
    Some(out)
}

fn content_matches(
    data: &[u8],
    query: &str,
    match_case: bool,
    hex_search: bool,
) -> Option<String> {
    if query.is_empty() {
        return Some(String::new());
    }
    if hex_search {
        let needle = parse_hex_needle(query)?;
        let pos = data.windows(needle.len()).position(|w| w == needle.as_slice())?;
        return Some(format!("Hex match at offset 0x{pos:X}"));
    }
    let text = String::from_utf8_lossy(data);
    let idx = if match_case {
        text.find(query)
    } else {
        text.to_ascii_lowercase().find(&query.to_ascii_lowercase())
    }?;
    let start = idx.saturating_sub(24);
    let end = (idx + query.len() + 36).min(text.len());
    let snippet: String = text
        .chars()
        .skip(text[..start].chars().count())
        .take(text[start..end].chars().count())
        .collect::<String>()
        .replace(['\r', '\n'], " ");
    Some(snippet)
}

/// Deep search across local folders and inside archives (name glob + text + hex, `F3`).
pub fn find_files(opts: &FindOptions) -> Result<Vec<FindMatch>, String> {
    let root = PathBuf::from(&opts.search_area);
    if !root.exists() {
        return Err(format!("Search area not found: {}", root.display()));
    }
    let max_results = if opts.max_results == 0 {
        500
    } else {
        opts.max_results
    };
    let mut matches = Vec::new();
    let has_content_query = !opts.text_query.trim().is_empty();

    // Case 1: Search directly inside a single archive
    if root.is_file() && is_known_archive_extension(&root) {
        search_inside_archive(&root, opts, has_content_query, max_results, &mut matches);
        return Ok(matches);
    }

    let walker = if opts.search_subfolders {
        WalkDir::new(&root)
    } else {
        WalkDir::new(&root).max_depth(1)
    };

    for entry in walker.into_iter().flatten() {
        if matches.len() >= max_results {
            break;
        }
        let p = entry.path();
        if p.is_dir() {
            continue;
        }
        let fname = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        let is_arc = is_known_archive_extension(p);

        if opts.search_files && glob_matches(&opts.name_pattern, fname, opts.match_case) {
            if !has_content_query {
                matches.push(FindMatch {
                    container_path: p
                        .parent()
                        .unwrap_or(&root)
                        .to_string_lossy()
                        .to_string(),
                    entry_path: p.to_string_lossy().to_string(),
                    in_archive: false,
                    size: entry.metadata().map(|m| m.len()).unwrap_or(0),
                    modified: None,
                    snippet: None,
                });
            } else if let Ok(data) = read_prefix_bytes(p, 512 * 1024) {
                if let Some(snip) = content_matches(
                    &data,
                    &opts.text_query,
                    opts.match_case,
                    opts.hex_search,
                ) {
                    matches.push(FindMatch {
                        container_path: p
                            .parent()
                            .unwrap_or(&root)
                            .to_string_lossy()
                            .to_string(),
                        entry_path: p.to_string_lossy().to_string(),
                        in_archive: false,
                        size: entry.metadata().map(|m| m.len()).unwrap_or(0),
                        modified: None,
                        snippet: Some(snip),
                    });
                }
            }
        }

        if opts.search_archives && is_arc && matches.len() < max_results {
            search_inside_archive(p, opts, has_content_query, max_results, &mut matches);
        }
    }

    Ok(matches)
}

fn read_prefix_bytes(path: &Path, max: usize) -> std::io::Result<Vec<u8>> {
    let mut f = File::open(path)?;
    let mut buf = Vec::new();
    std::io::Read::by_ref(&mut f).take(max as u64).read_to_end(&mut buf)?;
    Ok(buf)
}

fn search_inside_archive(
    archive: &Path,
    opts: &FindOptions,
    has_content_query: bool,
    max_results: usize,
    out: &mut Vec<FindMatch>,
) {
    let Ok((_, entries, _, _, _)) = read_all_archive_entries(archive, None) else {
        return;
    };
    for e in entries {
        if out.len() >= max_results {
            break;
        }
        if e.is_dir || (opts.skip_encrypted && e.encrypted) {
            continue;
        }
        if !glob_matches(&opts.name_pattern, &e.name, opts.match_case)
            && !glob_matches(&opts.name_pattern, &e.path, opts.match_case)
        {
            continue;
        }
        if !has_content_query {
            out.push(FindMatch {
                container_path: archive.to_string_lossy().to_string(),
                entry_path: e.path,
                in_archive: true,
                size: e.size,
                modified: e.modified,
                snippet: None,
            });
        } else if let Ok((bytes, _, _)) = read_entry_bytes(archive, &e.path, None, 256 * 1024) {
            if let Some(snip) = content_matches(
                &bytes,
                &opts.text_query,
                opts.match_case,
                opts.hex_search,
            ) {
                out.push(FindMatch {
                    container_path: archive.to_string_lossy().to_string(),
                    entry_path: e.path,
                    in_archive: true,
                    size: e.size,
                    modified: e.modified,
                    snippet: Some(snip),
                });
            }
        }
    }
}

/// Generates HTML, Text, or CSV archive inventory reports (`Alt+G`).
pub fn generate_report(opts: &ReportOptions, password: Option<&str>) -> Result<ReportResult, String> {
    let src = PathBuf::from(&opts.source_path);
    let mut entries = if src.is_dir() {
        list_disk_dir(&src, false)?.entries
    } else {
        read_all_archive_entries(&src, password)?.1
    };

    match opts.sort_by.as_str() {
        "size" => entries.sort_by(|a, b| b.size.cmp(&a.size)),
        "packed" => entries.sort_by(|a, b| b.packed_size.cmp(&a.packed_size)),
        "date" => entries.sort_by(|a, b| b.modified.cmp(&a.modified)),
        _ => entries.sort_by(|a, b| a.path.to_ascii_lowercase().cmp(&b.path.to_ascii_lowercase())),
    }

    let total_size: u64 = entries.iter().map(|e| e.size).sum();
    let total_packed: u64 = entries.iter().map(|e| e.packed_size).sum();
    let count = entries.len();

    let content = match opts.format.as_str() {
        "csv" => {
            let mut s = String::from("Path");
            if opts.include_size {
                s.push_str(",Size");
            }
            if opts.include_packed {
                s.push_str(",Packed");
            }
            if opts.include_date {
                s.push_str(",Modified");
            }
            if opts.include_checksum {
                s.push_str(",CRC32");
            }
            s.push('\n');
            for e in &entries {
                s.push_str(&format!("\"{}\"", e.path.replace('"', "\"\"")));
                if opts.include_size {
                    s.push_str(&format!(",{}", e.size));
                }
                if opts.include_packed {
                    s.push_str(&format!(",{}", e.packed_size));
                }
                if opts.include_date {
                    s.push_str(&format!(",\"{}\"", e.modified.as_deref().unwrap_or("")));
                }
                if opts.include_checksum {
                    s.push_str(&format!(",{}", e.crc32.as_deref().unwrap_or("")));
                }
                s.push('\n');
            }
            s
        }
        "html" => {
            let mut h = format!(
                "<!doctype html><html><head><meta charset='utf-8'><title>Cinch Report — {}</title>\
                 <style>body{{font-family:'Segoe UI',system-ui,sans-serif;margin:28px;color:#111827;background:#f8fafc}}\
                 h1{{font-size:20px;margin:0 0 6px}}p.meta{{color:#64748b;margin:0 0 18px;font-size:13px}}\
                 table{{width:100%;border-collapse:collapse;background:#fff;border:1px solid #e2e8f0;font-size:13px}}\
                 th,td{{padding:8px 10px;border-bottom:1px solid #e2e8f0;text-align:left}}\
                 th{{background:#f1f5f9;font-weight:600}}td.num{{text-align:right;font-variant-numeric:tabular-nums}}\
                 tfoot td{{font-weight:700;background:#f8fafc}}</style></head><body>",
                escape_html(&opts.source_path)
            );
            if opts.include_headers {
                h.push_str(&format!(
                    "<h1>Cinch Archive Report</h1><p class='meta'>Source: {} &bull; {} items &bull; Total {} bytes</p>",
                    escape_html(&opts.source_path),
                    count,
                    total_size
                ));
            }
            h.push_str("<table><thead><tr><th>Name / Path</th>");
            if opts.include_size {
                h.push_str("<th style='text-align:right'>Size</th>");
            }
            if opts.include_packed {
                h.push_str("<th style='text-align:right'>Packed</th>");
            }
            if opts.include_date {
                h.push_str("<th>Modified</th>");
            }
            if opts.include_checksum {
                h.push_str("<th>CRC32</th>");
            }
            h.push_str("</tr></thead><tbody>");
            for e in &entries {
                h.push_str(&format!("<tr><td>{}</td>", escape_html(&e.path)));
                if opts.include_size {
                    h.push_str(&format!("<td class='num'>{}</td>", e.size));
                }
                if opts.include_packed {
                    h.push_str(&format!("<td class='num'>{}</td>", e.packed_size));
                }
                if opts.include_date {
                    h.push_str(&format!(
                        "<td>{}</td>",
                        escape_html(e.modified.as_deref().unwrap_or(""))
                    ));
                }
                if opts.include_checksum {
                    h.push_str(&format!(
                        "<td><code>{}</code></td>",
                        escape_html(e.crc32.as_deref().unwrap_or(""))
                    ));
                }
                h.push_str("</tr>");
            }
            h.push_str("</tbody>");
            if opts.include_headers {
                h.push_str(&format!(
                    "<tfoot><tr><td>Total ({count} entries)</td>{}{}{}{}</tr></tfoot>",
                    if opts.include_size {
                        format!("<td class='num'>{total_size}</td>")
                    } else {
                        String::new()
                    },
                    if opts.include_packed {
                        format!("<td class='num'>{total_packed}</td>")
                    } else {
                        String::new()
                    },
                    if opts.include_date { "<td></td>" } else { "" },
                    if opts.include_checksum { "<td></td>" } else { "" }
                ));
            }
            h.push_str("</table></body></html>");
            h
        }
        _ => {
            let mut s = String::new();
            if opts.include_headers {
                s.push_str(&format!("Cinch Archive Report\nSource: {}\nEntries: {count}\n\n", opts.source_path));
            }
            for e in &entries {
                s.push_str(&e.path);
                if opts.include_size {
                    s.push_str(&format!("\t{} B", e.size));
                }
                if opts.include_packed {
                    s.push_str(&format!("\tpacked {} B", e.packed_size));
                }
                if opts.include_date {
                    s.push_str(&format!("\t{}", e.modified.as_deref().unwrap_or("-")));
                }
                if opts.include_checksum {
                    s.push_str(&format!("\t{}", e.crc32.as_deref().unwrap_or("-")));
                }
                s.push('\n');
            }
            if opts.include_headers {
                s.push_str(&format!(
                    "\nTotal: {count} entries, {total_size} bytes ({total_packed} bytes packed)\n"
                ));
            }
            s
        }
    };

    let mut saved_path = None;
    if let Some(ref dest) = opts.output_path {
        if !dest.trim().is_empty() {
            fs::write(dest, &content).map_err(|e| format!("Failed saving report: {e}"))?;
            saved_path = Some(dest.clone());
        }
    }

    Ok(ReportResult {
        content,
        saved_path,
        entry_count: count,
    })
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Real multi-threaded compression + decompression + CRC32 verification benchmark (`Alt+B`).
pub fn run_benchmark(requested_threads: usize, iterations: usize) -> BenchmarkResult {
    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let threads = requested_threads.clamp(1, logical.max(1));
    let iters = iterations.clamp(1, 32);

    // Deterministic 1 MiB mixed-entropy realistic workload (text + structured JSON + binary)
    let mut payload = Vec::with_capacity(1024 * 1024);
    let mut state: u64 = 0xC14C_4001_2026_BEEF;
    while payload.len() < 1024 * 1024 {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let line = format!(
            "{{\"id\":{},\"name\":\"cinch_block_{:08x}\",\"status\":\"active\",\"payload\":\"{}\"}}\n",
            payload.len(),
            (state >> 32) as u32,
            "ABCDEFGHIJKLMNOP0123456789".repeat(((state % 4) + 1) as usize)
        );
        payload.extend_from_slice(line.as_bytes());
    }
    payload.truncate(1024 * 1024);

    let mut expected_crc = Crc32::new();
    expected_crc.update(&payload);
    let expected_crc = expected_crc.finalize();

    // Measure 1-thread baseline (1 block)
    let st_start = Instant::now();
    let _ = bench_one_block(&payload, expected_crc);
    let st_secs = st_start.elapsed().as_secs_f64().max(0.0001);
    let single_thread_kbps = (payload.len() as f64 / 1024.0) / st_secs;

    // Multi-threaded run via dedicated Rayon thread pool
    let errors = AtomicUsize::new(0);
    let total_blocks = threads * iters;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build();

    let mt_start = Instant::now();
    let run_fn = || {
        (0..total_blocks).into_par_iter().for_each(|_| {
            if !bench_one_block(&payload, expected_crc) {
                errors.fetch_add(1, Ordering::Relaxed);
            }
        });
    };
    match pool {
        Ok(p) => p.install(run_fn),
        Err(_) => run_fn(),
    }
    let elapsed = mt_start.elapsed();
    let secs = elapsed.as_secs_f64().max(0.0001);
    let total_bytes = (total_blocks as f64) * (payload.len() as f64);
    let processed_mb = total_bytes / (1024.0 * 1024.0);
    let speed_kbps = (total_bytes / 1024.0) / secs;

    BenchmarkResult {
        threads,
        elapsed_ms: elapsed.as_millis() as u64,
        processed_mb,
        speed_kbps,
        single_thread_kbps,
        errors_found: errors.load(Ordering::Relaxed),
        cpu_logical_cores: logical,
    }
}

fn bench_one_block(data: &[u8], expected_crc: u32) -> bool {
    let mut enc = DeflateEncoder::new(Vec::with_capacity(data.len() / 2), Compression::default());
    if enc.write_all(data).is_err() {
        return false;
    }
    let Ok(compressed) = enc.finish() else {
        return false;
    };
    let mut dec = DeflateDecoder::new(&compressed[..]);
    let mut out = Vec::with_capacity(data.len());
    if dec.read_to_end(&mut out).is_err() {
        return false;
    }
    let mut h = Crc32::new();
    h.update(&out);
    h.finalize() == expected_crc
}
