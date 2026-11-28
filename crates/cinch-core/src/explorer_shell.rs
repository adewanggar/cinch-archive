use std::path::{Path, PathBuf};

fn locate_icon_path(exe_path: &str) -> String {
    let p = Path::new(exe_path);
    if let Some(dir) = p.parent() {
        let sibling_ico = dir.join("cinch.ico");
        if sibling_ico.exists() {
            return format!("{},0", sibling_ico.display());
        }
        // Fallback: project root assets/cinch.ico
        if let Some(root) = dir.parent().and_then(|d| d.parent()) {
            let assets_ico = root.join("assets").join("cinch.ico");
            if assets_ico.exists() {
                return format!("{},0", assets_ico.display());
            }
        }
    }
    format!("{exe_path},0")
}

/// Registers a clean cascaded "Cinch >" Explorer context menu in HKCU (no Admin required)
/// matching WinRAR's nested submenu layout, AND registers the Windows 11 modern top-level
/// Sparse MSIX package when Developer Mode is enabled.
pub fn install_shell_context_menu(exe_path: &str) -> Result<String, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = exe_path;
        return Err("Explorer shell integration is Windows-only.".to_string());
    }

    #[cfg(target_os = "windows")]
    {
        use winreg::RegKey;
        use winreg::enums::HKEY_CURRENT_USER;

        // Clean up any legacy flat entries first
        let _ = uninstall_legacy_flat_keys();

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let icon = locate_icon_path(exe_path);

        // 1. Cascaded submenu for all files (*)
        let file_root = r"Software\Classes\*\shell\Cinch";
        let (fkey, _) = hkcu
            .create_subkey(file_root)
            .map_err(|e| format!("Registry create failed: {e}"))?;
        fkey.set_value("MUIVerb", &"Cinch")
            .map_err(|e| e.to_string())?;
        fkey.set_value("Icon", &icon).map_err(|e| e.to_string())?;
        fkey.set_value("SubCommands", &"")
            .map_err(|e| e.to_string())?;

        let file_verbs = [
            ("01Open", "Open with Cinch", format!("\"{exe_path}\" \"%1\"")),
            (
                "02ExtractFiles",
                "Extract files...",
                format!("\"{exe_path}\" --extract \"%1\""),
            ),
            (
                "03ExtractToFolder",
                "Extract to archive folder\\",
                format!("\"{exe_path}\" --extract-to-folder \"%1\""),
            ),
            (
                "04ExtractHere",
                "Extract Here",
                format!("\"{exe_path}\" --extract-here \"%1\""),
            ),
            (
                "05TestArchive",
                "Test archive",
                format!("\"{exe_path}\" --test-gui \"%1\""),
            ),
            (
                "06AddToArchive",
                "Add to archive...",
                format!("\"{exe_path}\" --add \"%1\""),
            ),
            (
                "07QuickZip",
                "Quick compress to .zip",
                format!("\"{exe_path}\" --quick-zip \"%1\""),
            ),
            (
                "08QuickCinch",
                "Quick compress to .cinch (5% Recovery)",
                format!("\"{exe_path}\" --quick-cinch \"%1\""),
            ),
        ];

        for (id, label, cmd) in file_verbs {
            let sub_path = format!(r"{file_root}\shell\{id}");
            let (sk, _) = hkcu.create_subkey(&sub_path).map_err(|e| e.to_string())?;
            sk.set_value("MUIVerb", &label).map_err(|e| e.to_string())?;
            sk.set_value("Icon", &icon).map_err(|e| e.to_string())?;
            let (ck, _) = sk.create_subkey("command").map_err(|e| e.to_string())?;
            ck.set_value("", &cmd).map_err(|e| e.to_string())?;
        }

        // 2. Cascaded submenu for Directories
        let dir_root = r"Software\Classes\Directory\shell\Cinch";
        let (dkey, _) = hkcu
            .create_subkey(dir_root)
            .map_err(|e| format!("Registry create failed: {e}"))?;
        dkey.set_value("MUIVerb", &"Cinch")
            .map_err(|e| e.to_string())?;
        dkey.set_value("Icon", &icon).map_err(|e| e.to_string())?;
        dkey.set_value("SubCommands", &"")
            .map_err(|e| e.to_string())?;

        let dir_verbs = [
            (
                "01AddToArchive",
                "Add to archive...",
                format!("\"{exe_path}\" --add \"%1\""),
            ),
            (
                "02QuickZip",
                "Quick compress folder to .zip",
                format!("\"{exe_path}\" --quick-zip \"%1\""),
            ),
            (
                "03QuickCinch",
                "Quick compress folder to .cinch (5% Recovery)",
                format!("\"{exe_path}\" --quick-cinch \"%1\""),
            ),
            ("04OpenFolder", "Browse in Cinch", format!("\"{exe_path}\" \"%1\"")),
        ];

        for (id, label, cmd) in dir_verbs {
            let sub_path = format!(r"{dir_root}\shell\{id}");
            let (sk, _) = hkcu.create_subkey(&sub_path).map_err(|e| e.to_string())?;
            sk.set_value("MUIVerb", &label).map_err(|e| e.to_string())?;
            sk.set_value("Icon", &icon).map_err(|e| e.to_string())?;
            let (ck, _) = sk.create_subkey("command").map_err(|e| e.to_string())?;
            ck.set_value("", &cmd).map_err(|e| e.to_string())?;
        }

        // 3. Associate .cinch files with our dedicated glass-shield document icon (cinch-doc.ico)
        let doc_icon = locate_doc_icon_path(exe_path);
        if let Ok((ext_k, _)) = hkcu.create_subkey(r"Software\Classes\.cinch") {
            let _ = ext_k.set_value("", &"Cinch.Archive");
        }
        if let Ok((prog_k, _)) = hkcu.create_subkey(r"Software\Classes\Cinch.Archive") {
            let _ = prog_k.set_value("", &"Cinch Protected Archive");
            if let Ok((ik, _)) = prog_k.create_subkey("DefaultIcon") {
                let _ = ik.set_value("", &doc_icon);
            }
            if let Ok((ok, _)) = prog_k.create_subkey(r"shell\open\command") {
                let _ = ok.set_value("", &format!("\"{exe_path}\" \"%1\""));
            }
        }

        // 4. Also locate Sparse MSIX manifest info for Windows 11 top-level menu
        let manifest = locate_sparse_manifest(exe_path);
        let note = if let Some(m) = manifest {
            format!(
                "Cascaded 'Cinch >' context menu installed in HKCU. For Windows 11 top-level modern menu (before 'Show more options'), enable Developer Mode and run scripts\\register-win11-menu.ps1 (manifest: {}).",
                m.display()
            )
        } else {
            "Cascaded 'Cinch >' context menu installed in HKCU.".to_string()
        };

        Ok(note)
    }
}

fn locate_doc_icon_path(exe_path: &str) -> String {
    let p = Path::new(exe_path);
    if let Some(dir) = p.parent() {
        let sibling = dir.join("cinch-doc.ico");
        if sibling.exists() {
            return format!("{},0", sibling.display());
        }
        if let Some(root) = dir.parent().and_then(|d| d.parent()) {
            let assets_ico = root.join("assets").join("cinch-doc.ico");
            if assets_ico.exists() {
                return format!("{},0", assets_ico.display());
            }
        }
    }
    locate_icon_path(exe_path)
}

fn locate_sparse_manifest(exe_path: &str) -> Option<PathBuf> {
    let p = Path::new(exe_path);
    let dir = p.parent()?;
    for cand in [
        dir.join("shell-pkg").join("AppxManifest.xml"),
        dir.parent()
            .and_then(|d| d.parent())
            .map(|r| r.join("shell-pkg").join("AppxManifest.xml"))
            .unwrap_or_default(),
    ] {
        if cand.exists() {
            return Some(cand);
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn uninstall_legacy_flat_keys() -> Result<(), String> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    for k in [
        r"Software\Classes\*\shell\CinchOpen",
        r"Software\Classes\*\shell\CinchAdd",
        r"Software\Classes\*\shell\CinchExtractHere",
        r"Software\Classes\Directory\shell\CinchAdd",
    ] {
        let _ = hkcu.delete_subkey_all(k);
    }
    Ok(())
}

pub fn uninstall_shell_context_menu() -> Result<String, String> {
    #[cfg(not(target_os = "windows"))]
    {
        return Err("Explorer shell integration is Windows-only.".to_string());
    }

    #[cfg(target_os = "windows")]
    {
        use winreg::RegKey;
        use winreg::enums::HKEY_CURRENT_USER;

        let _ = uninstall_legacy_flat_keys();
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        for subkey in [
            r"Software\Classes\*\shell\Cinch",
            r"Software\Classes\Directory\shell\Cinch",
        ] {
            let _ = hkcu.delete_subkey_all(subkey);
        }
        Ok("Cinch Explorer context menu removed from HKCU.".to_string())
    }
}
