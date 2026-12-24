//! `wrat app install` off the Mac: a launcher in the app menu with the icon. The
//! macOS bundle lives in macapp.rs.

#[cfg(target_os = "linux")]
pub fn install() -> Result<String, String> {
    let data = dirs::data_dir().ok_or("no data directory")?;
    let icon_dir = data.join("icons/hicolor/256x256/apps");
    let apps = data.join("applications");
    std::fs::create_dir_all(&icon_dir).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&apps).map_err(|e| e.to_string())?;
    crate::icon::write_png(&icon_dir.join("wrat.png"), 256, &crate::icon::render(256))?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let entry = apps.join("wrat.desktop");
    std::fs::write(
        &entry,
        format!(
            "[Desktop Entry]\nType=Application\nName=wrat\nComment=Talk, get text\nExec=\"{}\"\nIcon=wrat\nTerminal=true\nCategories=AudioVideo;Audio;Utility;\n",
            exe.display()
        ),
    )
    .map_err(|e| e.to_string())?;
    Ok(format!(
        "installed {}, wrat is in your app menu",
        entry.display()
    ))
}

#[cfg(target_os = "linux")]
pub fn uninstall() -> Result<String, String> {
    let data = dirs::data_dir().ok_or("no data directory")?;
    let _ = std::fs::remove_file(data.join("icons/hicolor/256x256/apps/wrat.png"));
    let _ = std::fs::remove_file(data.join("applications/wrat.desktop"));
    Ok("removed".into())
}

#[cfg(target_os = "windows")]
fn shortcut_path() -> Result<std::path::PathBuf, String> {
    Ok(dirs::data_dir()
        .ok_or("no data directory")?
        .join("Microsoft/Windows/Start Menu/Programs/wrat.lnk"))
}

/// An .ico is a small directory in front of one PNG, which Vista and later read.
#[cfg(target_os = "windows")]
fn write_ico(path: &std::path::Path) -> Result<(), String> {
    let png_path = path.with_extension("png");
    crate::icon::write_png(&png_path, 256, &crate::icon::render(256))?;
    let png = std::fs::read(&png_path).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(png_path);
    let mut ico = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
    ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes());
    ico.extend_from_slice(&png);
    std::fs::write(path, ico).map_err(|e| e.to_string())
}

#[cfg(target_os = "windows")]
pub fn install() -> Result<String, String> {
    let dir = crate::folders::data_dir()
        .ok_or("no data directory")?
        .join("wrat");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let ico = dir.join("wrat.ico");
    write_ico(&ico)?;
    let exe = crate::folders::own_exe().ok_or("could not resolve wrat binary path")?;
    let link = shortcut_path()?;
    // In single quotes PowerShell takes everything as it is but a quote.
    let quoted = |p: &std::path::Path| p.display().to_string().replace('\'', "''");
    let script = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}');$s.TargetPath='{}';$s.IconLocation='{}';$s.Save()",
        quoted(&link),
        quoted(&exe),
        quoted(&ico)
    );
    let mut powershell = std::process::Command::new("powershell");
    let ok = crate::child::quiet(powershell.args(["-NoProfile", "-Command", &script]))
        .status()
        .map_err(|e| e.to_string())?;
    if !ok.success() {
        return Err("could not create the Start menu shortcut".into());
    }
    Ok("wrat is in your Start menu".into())
}

#[cfg(target_os = "windows")]
pub fn uninstall() -> Result<String, String> {
    let _ = std::fs::remove_file(shortcut_path()?);
    if let Some(data) = crate::folders::data_dir() {
        let _ = std::fs::remove_file(data.join("wrat").join("wrat.ico"));
    }
    Ok("removed".into())
}
