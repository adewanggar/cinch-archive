#![cfg(target_os = "windows")]

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};

use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_INVALIDARG, E_NOINTERFACE, HINSTANCE,
    HMODULE, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{
    CoTaskMemAlloc, IBindCtx, IClassFactory, IClassFactory_Impl,
};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::Win32::UI::Shell::{
    ECF_DEFAULT, ECF_HASSUBCOMMANDS, ECS_ENABLED, ECS_HIDDEN, IEnumExplorerCommand,
    IEnumExplorerCommand_Impl, IExplorerCommand, IExplorerCommand_Impl, IShellItemArray,
    SIGDN_FILESYSPATH,
};
use windows_core::{BOOL, GUID, HRESULT, Interface, PWSTR, Ref, Result, implement};

/// Unique COM CLSID matching `shell-pkg/AppxManifest.xml`.
pub const CLSID_CINCH_ROOT: GUID = GUID::from_u128(0xc14c4e01_7a2f_4b9e_9d31_5f8a2c6e1001);

static DLL_MODULE: AtomicIsize = AtomicIsize::new(0);
static ACTIVE_OBJECTS: AtomicU32 = AtomicU32::new(0);

const ARCHIVE_EXTS: &[&str] = &[
    "zip", "cinch", "7z", "rar", "tar", "gz", "tgz", "bz2", "tbz2", "tbz", "xz", "txz", "zst",
    "tzst", "cab", "iso", "jar", "war", "apk", "msix", "appx", "zipx", "001",
];

fn dll_dir() -> PathBuf {
    let raw = DLL_MODULE.load(Ordering::Relaxed);
    if raw != 0 {
        let hmod = HMODULE(raw as *mut c_void);
        let mut buf = [0u16; 1024];
        let len = unsafe { GetModuleFileNameW(Some(hmod), &mut buf) } as usize;
        if len > 0 && len < buf.len() {
            let p = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
            if let Some(dir) = p.parent() {
                return dir.to_path_buf();
            }
        }
    }
    PathBuf::from(".")
}

fn cinch_exe_path() -> PathBuf {
    let dir = dll_dir();
    let cand = dir.join("cinch.exe");
    if cand.exists() {
        return cand;
    }
    dir.join("target").join("release").join("cinch.exe")
}

fn cinch_icon_spec() -> String {
    let dir = dll_dir();
    let ico = dir.join("cinch.ico");
    if ico.exists() {
        return format!("{},0", ico.display());
    }
    let assets_ico = dir.join("assets").join("cinch.ico");
    if assets_ico.exists() {
        return format!("{},0", assets_ico.display());
    }
    format!("{},0", cinch_exe_path().display())
}

fn to_cotaskmem_pwstr(s: &str) -> Result<PWSTR> {
    let wide: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * std::mem::size_of::<u16>();
    let ptr = unsafe { CoTaskMemAlloc(bytes) } as *mut u16;
    if ptr.is_null() {
        return Err(windows_core::Error::from(
            windows::Win32::Foundation::E_OUTOFMEMORY,
        ));
    }
    unsafe {
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
    }
    Ok(PWSTR(ptr))
}

fn extract_paths(items: Ref<'_, IShellItemArray>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Some(arr) = items.as_ref() else {
        return out;
    };
    let count = unsafe { arr.GetCount().unwrap_or(0) };
    for i in 0..count {
        if let Ok(item) = unsafe { arr.GetItemAt(i) } {
            if let Ok(pwstr) = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) } {
                if let Ok(s) = unsafe { pwstr.to_string() } {
                    out.push(PathBuf::from(s));
                }
                unsafe {
                    windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0 as *const c_void));
                }
            }
        }
    }
    out
}

fn is_archive_path(p: &Path) -> bool {
    if !p.is_file() {
        return false;
    }
    let lower = p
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
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| ARCHIVE_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn strip_archive_ext(p: &Path) -> String {
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("archive");
    let lower = name.to_ascii_lowercase();
    for dbl in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
        if lower.ends_with(dbl) {
            return name[..name.len() - dbl.len()].to_string();
        }
    }
    p.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name)
        .to_string()
}

fn item_base_stem(p: &Path) -> String {
    if p.is_dir() {
        p.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("archive")
            .to_string()
    } else {
        p.file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or("archive")
            .to_string()
    }
}

#[derive(Clone, Copy)]
enum SubAction {
    OpenWithCinch,
    ExtractFiles,
    ExtractToFolder,
    ExtractHere,
    TestArchive,
    AddToArchive,
    QuickZip,
    QuickCinch,
}

impl SubAction {
    fn guid(self) -> GUID {
        let base: u128 = 0xc14c4e01_7a2f_4b9e_9d31_5f8a2c6e1100;
        let idx = match self {
            Self::OpenWithCinch => 1,
            Self::ExtractFiles => 2,
            Self::ExtractToFolder => 3,
            Self::ExtractHere => 4,
            Self::TestArchive => 5,
            Self::AddToArchive => 6,
            Self::QuickZip => 7,
            Self::QuickCinch => 8,
        };
        GUID::from_u128(base + idx)
    }
}

#[implement(IExplorerCommand)]
struct CinchSubCommand {
    action: SubAction,
}

impl CinchSubCommand {
    fn new(action: SubAction) -> Self {
        ACTIVE_OBJECTS.fetch_add(1, Ordering::Relaxed);
        Self { action }
    }
}

impl Drop for CinchSubCommand {
    fn drop(&mut self) {
        ACTIVE_OBJECTS.fetch_sub(1, Ordering::Relaxed);
    }
}

impl IExplorerCommand_Impl for CinchSubCommand_Impl {
    fn GetTitle(&self, psiitemarray: Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        let paths = extract_paths(psiitemarray);
        let first = paths.first();
        let title = match self.action {
            SubAction::OpenWithCinch => "Open with Cinch".to_string(),
            SubAction::ExtractFiles => "Extract files...".to_string(),
            SubAction::ExtractToFolder => {
                if let Some(p) = first {
                    format!("Extract to \"{}\\\"", strip_archive_ext(p))
                } else {
                    "Extract to folder".to_string()
                }
            }
            SubAction::ExtractHere => "Extract Here".to_string(),
            SubAction::TestArchive => "Test archive".to_string(),
            SubAction::AddToArchive => "Add to archive...".to_string(),
            SubAction::QuickZip => {
                if let Some(p) = first {
                    let stem = if paths.len() > 1 {
                        p.parent()
                            .and_then(|d| d.file_name())
                            .and_then(|n| n.to_str())
                            .unwrap_or("archive")
                            .to_string()
                    } else {
                        item_base_stem(p)
                    };
                    format!("Add to \"{stem}.zip\"")
                } else {
                    "Add to ZIP".to_string()
                }
            }
            SubAction::QuickCinch => {
                if let Some(p) = first {
                    let stem = if paths.len() > 1 {
                        p.parent()
                            .and_then(|d| d.file_name())
                            .and_then(|n| n.to_str())
                            .unwrap_or("archive")
                            .to_string()
                    } else {
                        item_base_stem(p)
                    };
                    format!("Add to \"{stem}.cinch\"")
                } else {
                    "Add to CINCH".to_string()
                }
            }
        };
        to_cotaskmem_pwstr(&title)
    }

    fn GetIcon(&self, _psiitemarray: Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        to_cotaskmem_pwstr(&cinch_icon_spec())
    }

    fn GetToolTip(&self, _psiitemarray: Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        to_cotaskmem_pwstr("Cinch Archive Manager")
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        Ok(self.action.guid())
    }

    fn GetState(
        &self,
        psiitemarray: Ref<'_, IShellItemArray>,
        _foktobeslow: BOOL,
    ) -> Result<u32> {
        let paths = extract_paths(psiitemarray);
        let single_archive = paths.len() == 1 && is_archive_path(&paths[0]);
        let visible = match self.action {
            SubAction::OpenWithCinch
            | SubAction::ExtractFiles
            | SubAction::ExtractToFolder
            | SubAction::ExtractHere
            | SubAction::TestArchive => single_archive,
            SubAction::AddToArchive => !paths.is_empty(),
            SubAction::QuickZip | SubAction::QuickCinch => !paths.is_empty() && !single_archive,
        };
        Ok(if visible {
            ECS_ENABLED.0 as u32
        } else {
            ECS_HIDDEN.0 as u32
        })
    }

    fn Invoke(
        &self,
        psiitemarray: Ref<'_, IShellItemArray>,
        _pbc: Ref<'_, IBindCtx>,
    ) -> Result<()> {
        let paths = extract_paths(psiitemarray);
        if paths.is_empty() {
            return Ok(());
        }
        let exe = cinch_exe_path();
        let mut cmd = Command::new(&exe);
        match self.action {
            SubAction::OpenWithCinch => {
                cmd.arg(&paths[0]);
            }
            SubAction::ExtractFiles => {
                cmd.arg("--extract").arg(&paths[0]);
            }
            SubAction::ExtractToFolder => {
                cmd.arg("--extract-to-folder").arg(&paths[0]);
            }
            SubAction::ExtractHere => {
                cmd.arg("--extract-here").arg(&paths[0]);
            }
            SubAction::TestArchive => {
                cmd.arg("--test-gui").arg(&paths[0]);
            }
            SubAction::AddToArchive => {
                cmd.arg("--add");
                for p in &paths {
                    cmd.arg(p);
                }
            }
            SubAction::QuickZip => {
                cmd.arg("--quick-zip");
                for p in &paths {
                    cmd.arg(p);
                }
            }
            SubAction::QuickCinch => {
                cmd.arg("--quick-cinch");
                for p in &paths {
                    cmd.arg(p);
                }
            }
        }
        let _ = cmd.spawn();
        Ok(())
    }

    fn GetFlags(&self) -> Result<u32> {
        Ok(ECF_DEFAULT.0 as u32)
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        Err(windows_core::Error::from(
            windows::Win32::Foundation::E_NOTIMPL,
        ))
    }
}

#[implement(IEnumExplorerCommand)]
struct CinchSubCommandEnum {
    commands: Vec<IExplorerCommand>,
    cursor: AtomicU32,
}

impl CinchSubCommandEnum {
    fn new() -> Self {
        ACTIVE_OBJECTS.fetch_add(1, Ordering::Relaxed);
        let actions = [
            SubAction::OpenWithCinch,
            SubAction::ExtractFiles,
            SubAction::ExtractToFolder,
            SubAction::ExtractHere,
            SubAction::TestArchive,
            SubAction::AddToArchive,
            SubAction::QuickZip,
            SubAction::QuickCinch,
        ];
        let commands = actions
            .into_iter()
            .map(|a| CinchSubCommand::new(a).into())
            .collect();
        Self {
            commands,
            cursor: AtomicU32::new(0),
        }
    }
}

impl Drop for CinchSubCommandEnum {
    fn drop(&mut self) {
        ACTIVE_OBJECTS.fetch_sub(1, Ordering::Relaxed);
    }
}

impl IEnumExplorerCommand_Impl for CinchSubCommandEnum_Impl {
    fn Next(
        &self,
        celt: u32,
        puelt: *mut Option<IExplorerCommand>,
        pceltfetched: *mut u32,
    ) -> HRESULT {
        if puelt.is_null() {
            return E_INVALIDARG;
        }
        let mut fetched = 0u32;
        while fetched < celt {
            let idx = self.cursor.load(Ordering::Relaxed) as usize;
            if idx >= self.commands.len() {
                break;
            }
            self.cursor.store((idx + 1) as u32, Ordering::Relaxed);
            unsafe {
                puelt
                    .add(fetched as usize)
                    .write(Some(self.commands[idx].clone()));
            }
            fetched += 1;
        }
        if !pceltfetched.is_null() {
            unsafe { *pceltfetched = fetched };
        }
        if fetched == celt { S_OK } else { S_FALSE }
    }

    fn Skip(&self, celt: u32) -> Result<()> {
        let cur = self.cursor.load(Ordering::Relaxed);
        let next = (cur + celt).min(self.commands.len() as u32);
        self.cursor.store(next, Ordering::Relaxed);
        Ok(())
    }

    fn Reset(&self) -> Result<()> {
        self.cursor.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn Clone(&self) -> Result<IEnumExplorerCommand> {
        let cloned = CinchSubCommandEnum::new();
        cloned
            .cursor
            .store(self.cursor.load(Ordering::Relaxed), Ordering::Relaxed);
        Ok(cloned.into())
    }
}

#[implement(IExplorerCommand)]
struct CinchRootCommand;

impl CinchRootCommand {
    fn new() -> Self {
        ACTIVE_OBJECTS.fetch_add(1, Ordering::Relaxed);
        Self
    }
}

impl Drop for CinchRootCommand {
    fn drop(&mut self) {
        ACTIVE_OBJECTS.fetch_sub(1, Ordering::Relaxed);
    }
}

impl IExplorerCommand_Impl for CinchRootCommand_Impl {
    fn GetTitle(&self, _psiitemarray: Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        to_cotaskmem_pwstr("Cinch")
    }

    fn GetIcon(&self, _psiitemarray: Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        to_cotaskmem_pwstr(&cinch_icon_spec())
    }

    fn GetToolTip(&self, _psiitemarray: Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        to_cotaskmem_pwstr("Cinch Archive Manager")
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        Ok(CLSID_CINCH_ROOT)
    }

    fn GetState(
        &self,
        _psiitemarray: Ref<'_, IShellItemArray>,
        _foktobeslow: BOOL,
    ) -> Result<u32> {
        Ok(ECS_ENABLED.0 as u32)
    }

    fn Invoke(
        &self,
        _psiitemarray: Ref<'_, IShellItemArray>,
        _pbc: Ref<'_, IBindCtx>,
    ) -> Result<()> {
        Ok(())
    }

    fn GetFlags(&self) -> Result<u32> {
        Ok(ECF_HASSUBCOMMANDS.0 as u32)
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        Ok(CinchSubCommandEnum::new().into())
    }
}

#[implement(IClassFactory)]
struct CinchClassFactory;

impl IClassFactory_Impl for CinchClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Ref<'_, windows_core::IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> Result<()> {
        if ppvobject.is_null() || riid.is_null() {
            return Err(windows_core::Error::from(E_INVALIDARG));
        }
        unsafe { *ppvobject = std::ptr::null_mut() };
        if punkouter.is_some() {
            return Err(windows_core::Error::from(CLASS_E_NOAGGREGATION));
        }
        let cmd: IExplorerCommand = CinchRootCommand::new().into();
        let hr = unsafe { cmd.query(&*riid, ppvobject) };
        if hr.is_ok() {
            Ok(())
        } else {
            Err(windows_core::Error::from(E_NOINTERFACE))
        }
    }

    fn LockServer(&self, flock: BOOL) -> Result<()> {
        if flock.as_bool() {
            ACTIVE_OBJECTS.fetch_add(1, Ordering::Relaxed);
        } else {
            ACTIVE_OBJECTS.fetch_sub(1, Ordering::Relaxed);
        }
        Ok(())
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(
    hinst: HINSTANCE,
    reason: u32,
    _reserved: *mut c_void,
) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        DLL_MODULE.store(hinst.0 as isize, Ordering::Relaxed);
    }
    BOOL(1)
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() || rclsid.is_null() || riid.is_null() {
        return E_INVALIDARG;
    }
    unsafe { *ppv = std::ptr::null_mut() };
    if unsafe { *rclsid } != CLSID_CINCH_ROOT {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = CinchClassFactory.into();
    unsafe { factory.query(&*riid, ppv) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllCanUnloadNow() -> HRESULT {
    if ACTIVE_OBJECTS.load(Ordering::Relaxed) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}
