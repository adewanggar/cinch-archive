use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressEvent {
    pub op_id: String,
    pub phase: String, // "extracting" | "compressing" | "testing" | "done" | "cancelled" | "error"
    pub archive_name: String,
    pub current_file: String,
    pub files_done: usize,
    pub total_files: usize,
    pub bytes_done: u64,
    pub total_bytes: u64,
    pub file_bytes_done: u64,
    pub file_total_bytes: u64,
    pub percent: f32,
    pub file_percent: f32,
    pub speed_bps: f64,
    pub elapsed_ms: u64,
    pub eta_ms: Option<u64>,
    pub paused: bool,
}

#[derive(Clone, Default)]
pub struct ProgressControl {
    pub cancelled: Arc<AtomicBool>,
    pub paused: Arc<AtomicBool>,
}

impl ProgressControl {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.paused.store(false, Ordering::SeqCst);
    }

    pub fn set_paused(&self, p: bool) {
        self.paused.store(p, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn check_pause_or_cancel(&self) -> Result<(), String> {
        while self.is_paused() {
            if self.is_cancelled() {
                return Err("Operation cancelled by user.".to_string());
            }
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        if self.is_cancelled() {
            return Err("Operation cancelled by user.".to_string());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveFormat {
    Zip,
    Cinch,
    SevenZ,
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    TarZst,
    Gz,
    Bz2,
    Xz,
    Zst,
    Rar4,
    Rar5,
    Cab,
    Iso,
    SfxZip,
    Unknown,
}

impl ArchiveFormat {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Zip => "ZIP",
            Self::Cinch => "CINCH",
            Self::SevenZ => "7Z",
            Self::Tar => "TAR",
            Self::TarGz => "TAR.GZ",
            Self::TarBz2 => "TAR.BZ2",
            Self::TarXz => "TAR.XZ",
            Self::TarZst => "TAR.ZST",
            Self::Gz => "GZ",
            Self::Bz2 => "BZ2",
            Self::Xz => "XZ",
            Self::Zst => "ZST",
            Self::Rar4 => "RAR4",
            Self::Rar5 => "RAR5",
            Self::Cab => "CAB",
            Self::Iso => "ISO",
            Self::SfxZip => "SFX (EXE)",
            Self::Unknown => "Unknown",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::Cinch => "cinch",
            Self::SevenZ => "7z",
            Self::Tar => "tar",
            Self::TarGz => "tar.gz",
            Self::TarBz2 => "tar.bz2",
            Self::TarXz => "tar.xz",
            Self::TarZst => "tar.zst",
            Self::Gz => "gz",
            Self::Bz2 => "bz2",
            Self::Xz => "xz",
            Self::Zst => "zst",
            Self::Rar4 | Self::Rar5 => "rar",
            Self::Cab => "cab",
            Self::Iso => "iso",
            Self::SfxZip => "exe",
            Self::Unknown => "",
        }
    }

    pub fn can_create(self) -> bool {
        matches!(
            self,
            Self::Zip
                | Self::Cinch
                | Self::SevenZ
                | Self::Tar
                | Self::TarGz
                | Self::TarBz2
                | Self::TarXz
                | Self::SfxZip
        )
    }

    pub fn can_modify_in_place(self) -> bool {
        matches!(self, Self::Zip | Self::Cinch | Self::SfxZip)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CompressionLevel {
    Store,
    Fastest,
    Fast,
    #[default]
    Normal,
    Good,
    Best,
}

impl CompressionLevel {
    pub fn deflate_level(self) -> i64 {
        match self {
            Self::Store => 0,
            Self::Fastest => 1,
            Self::Fast => 3,
            Self::Normal => 6,
            Self::Good => 7,
            Self::Best => 9,
        }
    }

    pub fn flate2_level(self) -> flate2::Compression {
        flate2::Compression::new(self.deflate_level() as u32)
    }

    pub fn bzip2_level(self) -> bzip2::Compression {
        match self {
            Self::Store | Self::Fastest => bzip2::Compression::fast(),
            Self::Fast | Self::Normal => bzip2::Compression::default(),
            Self::Good | Self::Best => bzip2::Compression::best(),
        }
    }

    pub fn lzma_preset(self) -> u32 {
        match self {
            Self::Store => 0,
            Self::Fastest => 1,
            Self::Fast => 3,
            Self::Normal => 6,
            Self::Good => 7,
            Self::Best => 9,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ZipMethod {
    Store,
    #[default]
    Deflate,
    BZip2,
    Lzma,
    Xz,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UpdateMode {
    #[default]
    AddAndReplace,
    AddAndUpdate,
    FreshenOnly,
    Synchronize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OverwriteMode {
    #[default]
    Overwrite,
    Skip,
    AutoRename,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PathMode {
    #[default]
    Relative,
    Full,
    Flat,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub packed_size: u64,
    pub ratio: f32,
    pub file_type: String,
    pub modified: Option<String>,
    pub created: Option<String>,
    pub accessed: Option<String>,
    pub attributes: String,
    pub crc32: Option<String>,
    pub blake2: Option<String>,
    pub encrypted: bool,
    pub method: String,
    pub is_archive: bool,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveInfo {
    pub letter: String,
    pub label: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskListing {
    pub current_path: String,
    pub parent_path: Option<String>,
    pub entries: Vec<FileEntry>,
    pub total_files: usize,
    pub total_folders: usize,
    pub total_size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveListing {
    pub archive_path: String,
    pub format: ArchiveFormat,
    pub format_label: String,
    pub subpath: String,
    pub flat_view: bool,
    pub entries: Vec<FileEntry>,
    pub total_files: usize,
    pub total_folders: usize,
    pub total_size: u64,
    pub packed_size: u64,
    pub ratio: f32,
    pub comment: String,
    pub encrypted: bool,
    pub locked: bool,
    pub solid: bool,
    pub has_recovery_record: bool,
    pub is_sfx: bool,
    pub unrar_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveInfo {
    pub path: String,
    pub format: ArchiveFormat,
    pub format_label: String,
    pub version_to_extract: String,
    pub host_os: String,
    pub total_folders: usize,
    pub total_files: usize,
    pub total_size: u64,
    pub packed_size: u64,
    pub archive_file_size: u64,
    pub ratio: f32,
    pub sfx_module_size: u64,
    pub comment: String,
    pub encrypted: bool,
    pub encryption_type: String,
    pub solid: bool,
    pub locked: bool,
    pub has_recovery_record: bool,
    pub recovery_percent: u8,
    pub volume_info: String,
    pub blake2_digest: String,
    pub sha256_digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SfxConfig {
    pub title: String,
    pub welcome_text: String,
    pub default_path: String,
    pub silent: bool,
    pub overwrite: bool,
    pub run_after: String,
    pub open_folder_after: bool,
}

impl Default for SfxConfig {
    fn default() -> Self {
        Self {
            title: "Cinch Self-Extracting Archive".to_string(),
            welcome_text: "Select a destination folder to extract the archived files.".to_string(),
            default_path: ".".to_string(),
            silent: false,
            overwrite: true,
            run_after: String::new(),
            open_folder_after: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateArchiveOptions {
    pub output_path: String,
    pub source_paths: Vec<String>,
    pub base_dir: Option<String>,
    pub format: ArchiveFormat,
    #[serde(default)]
    pub compression_level: CompressionLevel,
    #[serde(default)]
    pub zip_method: ZipMethod,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub encrypt_headers: bool,
    #[serde(default)]
    pub solid: bool,
    #[serde(default)]
    pub create_sfx: bool,
    #[serde(default)]
    pub sfx_config: Option<SfxConfig>,
    #[serde(default)]
    pub recovery_percent: u8,
    #[serde(default)]
    pub lock_archive: bool,
    #[serde(default)]
    pub test_after: bool,
    #[serde(default)]
    pub delete_after: bool,
    #[serde(default)]
    pub split_volume_bytes: Option<u64>,
    #[serde(default)]
    pub comment: Option<String>,
    #[serde(default)]
    pub update_mode: UpdateMode,
    #[serde(default)]
    pub exclude_patterns: Vec<String>,
    #[serde(default)]
    pub store_only_patterns: Vec<String>,
    #[serde(default)]
    pub separate_archives: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateArchiveResult {
    pub output_paths: Vec<String>,
    pub files_added: usize,
    pub total_input_bytes: u64,
    pub output_bytes: u64,
    pub ratio: f32,
    pub elapsed_ms: u64,
    pub tested_ok: Option<bool>,
    pub recovery_path: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractOptions {
    pub archive_path: String,
    pub dest_dir: String,
    #[serde(default)]
    pub entries: Vec<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub overwrite_mode: OverwriteMode,
    #[serde(default)]
    pub path_mode: PathMode,
    #[serde(default)]
    pub keep_broken: bool,
    #[serde(default)]
    pub open_explorer_after: bool,
    #[serde(default)]
    pub delete_archive_after: bool,
    #[serde(default)]
    pub excluded_extensions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractResult {
    pub dest_dir: String,
    pub files_extracted: usize,
    pub folders_created: usize,
    pub skipped: usize,
    pub bytes_written: u64,
    pub elapsed_ms: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestEntryError {
    pub entry: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestResult {
    pub archive_path: String,
    pub format_label: String,
    pub total_checked: usize,
    pub ok_count: usize,
    pub error_count: usize,
    pub errors: Vec<TestEntryError>,
    pub recovery_verified: Option<bool>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProtectResult {
    pub archive_path: String,
    pub recovery_location: String,
    pub embedded: bool,
    pub data_shards: usize,
    pub parity_shards: usize,
    pub recovery_percent: u8,
    pub recovery_bytes: u64,
    pub payload_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepairResult {
    pub original_path: String,
    pub repaired_path: String,
    pub method: String,
    pub shards_reconstructed: usize,
    pub entries_recovered: usize,
    pub entries_skipped: usize,
    pub sha256_verified: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvertOptions {
    pub archive_paths: Vec<String>,
    pub target_format: ArchiveFormat,
    pub dest_dir: Option<String>,
    pub compression_level: CompressionLevel,
    pub zip_method: ZipMethod,
    pub password: Option<String>,
    pub delete_originals: bool,
    pub skip_encrypted: bool,
    pub lowest_allowed_ratio: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvertItemResult {
    pub source_path: String,
    pub output_path: Option<String>,
    pub status: String,
    pub original_bytes: u64,
    pub converted_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvertResult {
    pub items: Vec<ConvertItemResult>,
    pub succeeded: usize,
    pub skipped: usize,
    pub failed: usize,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FindOptions {
    pub search_area: String,
    pub name_pattern: String,
    #[serde(default)]
    pub text_query: String,
    #[serde(default)]
    pub match_case: bool,
    #[serde(default)]
    pub hex_search: bool,
    #[serde(default = "default_true")]
    pub search_subfolders: bool,
    #[serde(default = "default_true")]
    pub search_files: bool,
    #[serde(default = "default_true")]
    pub search_archives: bool,
    #[serde(default)]
    pub skip_encrypted: bool,
    #[serde(default)]
    pub max_results: usize,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FindMatch {
    pub container_path: String,
    pub entry_path: String,
    pub in_archive: bool,
    pub size: u64,
    pub modified: Option<String>,
    pub snippet: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportOptions {
    pub source_path: String,
    pub output_path: Option<String>,
    pub format: String, // "html" | "txt" | "csv"
    pub include_size: bool,
    pub include_packed: bool,
    pub include_date: bool,
    pub include_checksum: bool,
    pub include_headers: bool,
    pub sort_by: String, // "name" | "size" | "packed" | "date"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportResult {
    pub content: String,
    pub saved_path: Option<String>,
    pub entry_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchmarkResult {
    pub threads: usize,
    pub elapsed_ms: u64,
    pub processed_mb: f64,
    pub speed_kbps: f64,
    pub single_thread_kbps: f64,
    pub errors_found: usize,
    pub cpu_logical_cores: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ViewerContent {
    pub entry_name: String,
    pub size: u64,
    pub truncated: bool,
    pub kind: String, // "text" | "hex" | "image"
    pub encoding: String,
    pub content: String,
    pub mime: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderTreeNode {
    pub name: String,
    pub path: String,
    pub has_children: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompressionProfile {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub format: ArchiveFormat,
    pub compression_level: CompressionLevel,
    pub zip_method: ZipMethod,
    pub solid: bool,
    pub recovery_percent: u8,
    pub create_sfx: bool,
    pub lock_archive: bool,
    pub test_after: bool,
    pub split_volume_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FavoriteEntry {
    pub id: String,
    pub name: String,
    pub path: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasswordPreset {
    pub id: String,
    pub label: String,
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityLogEntry {
    pub timestamp: String,
    pub level: String,
    pub operation: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub theme: String, // "daylight" | "obsidian" | "heritage"
    pub show_toolbar_labels: bool,
    pub show_folder_tree: bool,
    pub show_comment_pane: bool,
    pub flat_view: bool,
    pub show_grid_lines: bool,
    pub exact_sizes: bool,
    pub show_archives_first: bool,
    pub default_extract_path: String,
    pub default_archive_format: ArchiveFormat,
    pub default_compression_level: CompressionLevel,
    pub prohibited_extensions: Vec<String>,
    pub visible_columns: Vec<String>,
    pub toolbar_buttons: Vec<String>,
    pub recent_archives: Vec<String>,
    pub default_password: String,
    pub name_encoding: String,
    pub shell_integrated: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: "daylight".to_string(),
            show_toolbar_labels: true,
            show_folder_tree: true,
            show_comment_pane: true,
            flat_view: false,
            show_grid_lines: false,
            exact_sizes: false,
            show_archives_first: true,
            default_extract_path: String::new(),
            default_archive_format: ArchiveFormat::Zip,
            default_compression_level: CompressionLevel::Normal,
            prohibited_extensions: vec![
                "*.pif".into(),
                "*.scr".into(),
                "*.hta".into(),
            ],
            visible_columns: vec![
                "name".into(),
                "size".into(),
                "packed".into(),
                "ratio".into(),
                "type".into(),
                "modified".into(),
                "crc32".into(),
                "attributes".into(),
            ],
            toolbar_buttons: vec![
                "add".into(),
                "extract_to".into(),
                "test".into(),
                "view".into(),
                "delete".into(),
                "find".into(),
                "wizard".into(),
                "info".into(),
                "repair".into(),
                "convert".into(),
                "sfx".into(),
                "benchmark".into(),
            ],
            recent_archives: Vec::new(),
            default_password: String::new(),
            name_encoding: "UTF-8".to_string(),
            shell_integrated: false,
        }
    }
}
