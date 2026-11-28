use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;

use cinch_core::engine::*;
use cinch_core::model::*;
use cinch_core::recovery::{is_archive_locked, lock_archive, protect_archive, repair_archive};
use cinch_core::tools::{convert_archives, find_files, generate_report, run_benchmark, view_file};

fn temp_workspace(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cinch_test_{}_{}",
        name,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn seed_sample_files(root: &PathBuf) -> PathBuf {
    let src = root.join("sample");
    fs::create_dir_all(src.join("nested")).unwrap();
    fs::write(
        src.join("hello.txt"),
        "Cinch means to tie tightly and also something effortless to do!\n".repeat(40),
    )
    .unwrap();
    fs::write(
        src.join("nested/data.json"),
        r#"{"app":"Cinch","engine":"rust","recovery":"reed-solomon","magic":"DEADBEEF"}"#,
    )
    .unwrap();
    fs::write(src.join("binary.bin"), (0u8..=255u8).cycle().take(4096).collect::<Vec<_>>())
        .unwrap();
    src
}

fn default_create(out: PathBuf, src: PathBuf, fmt: ArchiveFormat) -> CreateArchiveOptions {
    CreateArchiveOptions {
        output_path: out.to_string_lossy().to_string(),
        source_paths: vec![src.to_string_lossy().to_string()],
        base_dir: Some(src.parent().unwrap().to_string_lossy().to_string()),
        format: fmt,
        compression_level: CompressionLevel::Normal,
        zip_method: ZipMethod::Deflate,
        password: None,
        encrypt_headers: false,
        solid: fmt == ArchiveFormat::SevenZ,
        create_sfx: false,
        sfx_config: None,
        recovery_percent: 0,
        lock_archive: false,
        test_after: true,
        delete_after: false,
        split_volume_bytes: None,
        comment: Some("Created by Cinch integration tests".into()),
        update_mode: UpdateMode::AddAndReplace,
        exclude_patterns: vec![],
        store_only_patterns: vec![],
        separate_archives: false,
    }
}

#[test]
fn zip_aes256_roundtrip_and_modifications() {
    let dir = temp_workspace("zip_aes");
    let src = seed_sample_files(&dir);
    let zip_path = dir.join("secure.zip");

    let mut opts = default_create(zip_path.clone(), src.clone(), ArchiveFormat::Zip);
    opts.password = Some("CinchSecret!2026".into());
    let created = create_archive(&opts).expect("create encrypted zip");
    assert_eq!(created.files_added, 3);
    assert_eq!(created.tested_ok, Some(true));

    // Listing & info
    let listing = list_archive(&zip_path, Some("CinchSecret!2026"), true, "").unwrap();
    assert!(listing.encrypted);
    assert_eq!(listing.total_files, 3);
    assert_eq!(listing.comment, "Created by Cinch integration tests");

    // Extract with correct password
    let out_dir = dir.join("extracted");
    let ext = extract_archive(&ExtractOptions {
        archive_path: zip_path.to_string_lossy().into(),
        dest_dir: out_dir.to_string_lossy().into(),
        entries: vec![],
        password: Some("CinchSecret!2026".into()),
        overwrite_mode: OverwriteMode::Overwrite,
        path_mode: PathMode::Relative,
        keep_broken: false,
        open_explorer_after: false,
        delete_archive_after: false,
        excluded_extensions: vec![],
    })
    .unwrap();
    assert_eq!(ext.files_extracted, 3);
    assert!(out_dir.join("sample/hello.txt").exists());

    // View encrypted entry inside archive
    let vw = view_file(
        Some(&zip_path),
        "sample/nested/data.json",
        Some("CinchSecret!2026"),
        "utf8",
    )
    .unwrap();
    assert!(vw.content.contains("reed-solomon"));

    // Rename & delete & comment & lock
    rename_entry_in_archive(&zip_path, "sample/hello.txt", "sample/greeting.txt").unwrap();
    let removed = delete_entries_in_archive(&zip_path, &["sample/binary.bin".into()]).unwrap();
    assert_eq!(removed, 1);
    set_archive_comment(&zip_path, "Updated comment").unwrap();
    lock_archive(&zip_path).unwrap();
    assert!(is_archive_locked(&zip_path));
    assert!(delete_entries_in_archive(&zip_path, &["sample/greeting.txt".into()]).is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cinch_reed_solomon_bit_exact_repair_after_corruption() {
    let dir = temp_workspace("rs_repair");
    let src = seed_sample_files(&dir);
    let arc_path = dir.join("shielded.cinch");

    let mut opts = default_create(arc_path.clone(), src, ArchiveFormat::Cinch);
    opts.recovery_percent = 15; // ~3 parity shards
    let created = create_archive(&opts).unwrap();
    assert!(created.recovery_path.is_some());

    let info_before = inspect_archive_info(&arc_path, None).unwrap();
    assert!(info_before.has_recovery_record);

    // Corrupt a chunk of bytes right in the middle of the archive payload!
    {
        let mut f = OpenOptions::new().read(true).write(true).open(&arc_path).unwrap();
        f.seek(SeekFrom::Start(120)).unwrap();
        f.write_all(&[0xFF; 64]).unwrap();
    }

    // Verify test fails on corrupted archive
    let bad_test = test_archive(&arc_path, None);
    assert!(bad_test.is_err() || bad_test.unwrap().error_count > 0);

    // Repair using embedded GF(2^8) Reed-Solomon recovery record!
    let rep_dir = dir.join("repaired");
    let rep = repair_archive(&arc_path, &rep_dir).unwrap();
    assert!(rep.sha256_verified, "Expected bit-exact SHA-256 recovery: {:?}", rep);
    assert!(rep.shards_reconstructed >= 1);

    let good_test = test_archive(std::path::Path::new(&rep.repaired_path), None).unwrap();
    assert_eq!(good_test.error_count, 0);
    assert_eq!(good_test.ok_count, good_test.total_checked);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn structural_zip_carver_repairs_corrupt_eocd_without_recovery() {
    let dir = temp_workspace("carver");
    let src = seed_sample_files(&dir);
    let zip_path = dir.join("damaged.zip");
    create_archive(&default_create(zip_path.clone(), src, ArchiveFormat::Zip)).unwrap();

    // Truncate off the Central Directory & EOCD completely!
    let orig_len = fs::metadata(&zip_path).unwrap().len();
    {
        let f = OpenOptions::new().write(true).open(&zip_path).unwrap();
        f.set_len(orig_len - 180).unwrap();
    }

    assert!(list_archive(&zip_path, None, true, "").is_err());

    let rep = repair_archive(&zip_path, &dir.join("out")).unwrap();
    assert!(rep.entries_recovered >= 2);
    let listed = list_archive(std::path::Path::new(&rep.repaired_path), None, true, "").unwrap();
    assert!(listed.total_files >= 2);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sevenz_tar_convert_find_report_and_benchmark() {
    let dir = temp_workspace("multi_fmt");
    let src = seed_sample_files(&dir);

    // 7Z solid roundtrip
    let p7z = dir.join("solid.7z");
    create_archive(&default_create(p7z.clone(), src.clone(), ArchiveFormat::SevenZ)).unwrap();
    let t7z = test_archive(&p7z, None).unwrap();
    assert_eq!(t7z.error_count, 0);

    // TAR.GZ roundtrip & Convert -> TAR.XZ
    let ptgz = dir.join("bundle.tar.gz");
    create_archive(&default_create(ptgz.clone(), src.clone(), ArchiveFormat::TarGz)).unwrap();
    let conv = convert_archives(&ConvertOptions {
        archive_paths: vec![ptgz.to_string_lossy().into()],
        target_format: ArchiveFormat::TarXz,
        dest_dir: Some(dir.join("converted").to_string_lossy().into()),
        compression_level: CompressionLevel::Fast,
        zip_method: ZipMethod::Deflate,
        password: None,
        delete_originals: false,
        skip_encrypted: false,
        lowest_allowed_ratio: None,
    })
    .unwrap();
    assert_eq!(conv.succeeded, 1);

    // Protect ZIP with sidecar .cinch.rev
    let pzip = dir.join("prot.zip");
    create_archive(&default_create(pzip.clone(), src, ArchiveFormat::Zip)).unwrap();
    let pr = protect_archive(&pzip, 10).unwrap();
    assert!(!pr.embedded);
    assert!(std::path::Path::new(&pr.recovery_location).exists());

    // Find inside archive by text content
    let hits = find_files(&FindOptions {
        search_area: pzip.to_string_lossy().into(),
        name_pattern: "*.json".into(),
        text_query: "reed-solomon".into(),
        match_case: false,
        hex_search: false,
        search_subfolders: true,
        search_files: true,
        search_archives: true,
        skip_encrypted: false,
        max_results: 50,
    })
    .unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].in_archive);

    // Generate HTML report
    let rep = generate_report(
        &ReportOptions {
            source_path: pzip.to_string_lossy().into(),
            output_path: Some(dir.join("report.html").to_string_lossy().into()),
            format: "html".into(),
            include_size: true,
            include_packed: true,
            include_date: true,
            include_checksum: true,
            include_headers: true,
            sort_by: "size".into(),
        },
        None,
    )
    .unwrap();
    assert!(rep.content.contains("Cinch Archive Report"));

    // Multi-threaded benchmark
    let bm = run_benchmark(2, 1);
    assert_eq!(bm.errors_found, 0);
    assert!(bm.speed_kbps > 0.0);

    // Zip-Slip path sanitization
    assert!(sanitize_archive_rel_path("../../Windows/evil.exe", false).is_none());
    assert!(sanitize_archive_rel_path("C:\\evil.exe", false).is_none());
    assert!(sanitize_archive_rel_path("ok/nested/file.txt", false).is_some());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn multi_volume_split_and_reassembly() {
    let dir = temp_workspace("split_vols");
    let big = dir.join("big.bin");
    // 250 KB random-ish incompressible bytes so split triggers with 80 KB volume size
    let mut state: u64 = 0x1234_5678_9ABC_DEF0;
    let mut bytes = Vec::with_capacity(250_000);
    for _ in 0..250_000 {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        bytes.push((state >> 56) as u8);
    }
    fs::write(&big, &bytes).unwrap();

    let mut opts = default_create(dir.join("split.zip"), big, ArchiveFormat::Zip);
    opts.compression_level = CompressionLevel::Store;
    opts.split_volume_bytes = Some(80_000);
    let res = create_archive(&opts).unwrap();
    assert!(res.output_paths.len() >= 3, "Expected >= 3 split volumes, got {:?}", res.output_paths);

    // Opening part01 transparently reassembles and verifies all volumes
    let part1 = PathBuf::from(&res.output_paths[0]);
    let tested = test_archive(&part1, None).unwrap();
    assert_eq!(tested.error_count, 0);
    assert_eq!(tested.ok_count, 1);

    let _ = fs::remove_dir_all(&dir);
}
