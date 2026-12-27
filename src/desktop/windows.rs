//! Windows integration: common dialogs, shell, registry and DWM.

use super::{Appearance, Res, rgba, text};
use crate::decode::EXTENSIONS;
use crate::i18n::t;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_READ, REG_NOTIFY_CHANGE_LAST_SET, RRF_RT_REG_DWORD, RegGetValueW,
    RegNotifyChangeKeyValue, RegOpenKeyExW,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    DesktopWallpaper, DragQueryFileW, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FileOpenDialog, FileSaveDialog, HDROP,
    IDesktopWallpaper, IFileOpenDialog, IFileSaveDialog, ILCreateFromPathW, ILFree, IShellItem, OAIF_EXEC,
    OPENASINFO, SHCreateItemFromParsingName, SHOpenFolderAndSelectItems, SHOpenWithDialog, SIGDN_FILESYSPATH,
    ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SW_SHOWNORMAL, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::{BOOL, HSTRING, PCWSTR, w};
use winit::platform::windows::{CornerPreference, IconExtWindows, WindowExtWindows};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Icon, Window};

/// Main window: owner of the dialogs.
static OWNER: AtomicIsize = AtomicIsize::new(0);

fn owner() -> Option<HWND> {
    let h = OWNER.load(Ordering::Relaxed);
    (h != 0).then_some(HWND(h as *mut _))
}

/// Icon, rounded corners (Windows 11) and system shadow.
pub fn dress_window(window: &Window) {
    if let Ok(RawWindowHandle::Win32(h)) = window.window_handle().map(|h| h.as_raw()) {
        OWNER.store(h.hwnd.get(), Ordering::Relaxed);
    }
    window.set_undecorated_shadow(true);
    window.set_corner_preference(CornerPreference::Round);
    window.set_window_icon(Icon::from_resource(1, None).ok());
    window.set_taskbar_icon(Icon::from_resource(1, Some((256, 256).into())).ok());
}

pub fn wait_for_composition() {
    // SAFETY: no arguments; without composition it returns a harmless error.
    _ = unsafe { DwmFlush() };
}

/// So that `--help` is visible when run from a terminal.
pub fn attach_console() {
    // SAFETY: fails with no effect if there is no parent console.
    _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Runs a COM request on its own thread. Cancelling is not an error.
fn run(f: impl FnOnce() -> windows::core::Result<()> + Send + 'static, on_error: impl FnOnce(String) + Send + 'static) {
    std::thread::spawn(move || {
        // SAFETY: each thread initializes and releases its own COM apartment.
        let res = unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let res = f();
            if com.is_ok() {
                CoUninitialize();
            }
            res
        };
        if let Err(e) = res
            && e.code() != ERROR_CANCELLED.to_hresult()
        {
            on_error(e.message());
        }
    });
}

fn failure(msg: String) -> windows::core::Error {
    windows::core::Error::new(windows::Win32::Foundation::E_FAIL, msg)
}

fn item_path(item: &IShellItem) -> windows::core::Result<PathBuf> {
    // SAFETY: the string is ours and freed once.
    unsafe {
        let p = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = OsString::from_wide(p.as_wide());
        CoTaskMemFree(Some(p.0.cast()));
        Ok(path.into())
    }
}

pub fn open_files(done: impl FnOnce(Vec<PathBuf>) + Send + 'static, err: impl FnOnce(String) + Send + 'static) {
    run(
        // SAFETY: the strings live until `Show` finishes.
        move || unsafe {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
            let name = HSTRING::from(t("Imágenes", "Images"));
            let spec = HSTRING::from(EXTENSIONS.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(";"));
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: PCWSTR(spec.as_ptr()) }])?;
            dialog.SetTitle(&HSTRING::from(t("Abrir imagen", "Open Image")))?;
            dialog.SetOptions(dialog.GetOptions()? | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST)?;
            dialog.Show(owner())?;
            let items = dialog.GetResults()?;
            let paths = (0..items.GetCount()?).filter_map(|i| item_path(&items.GetItemAt(i).ok()?).ok());
            done(paths.collect());
            Ok(())
        },
        err,
    );
}

pub fn save_file(
    name: String,
    folder: Option<PathBuf>,
    done: impl FnOnce(PathBuf) + Send + 'static,
    err: impl FnOnce(String) + Send + 'static,
) {
    run(
        // SAFETY: same as in `open_files`.
        move || unsafe {
            let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL)?;
            dialog.SetTitle(&HSTRING::from(t("Guardar copia", "Save a Copy")))?;
            dialog.SetFileName(&HSTRING::from(name))?;
            if let Some(f) = folder
                && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(f.as_path()), None)
            {
                dialog.SetFolder(&item)?;
            }
            dialog.Show(owner())?;
            done(item_path(&dialog.GetResult()?)?);
            Ok(())
        },
        err,
    );
}

pub fn open_with(path: PathBuf, err: impl FnOnce(String) + Send + 'static) {
    run(
        move || {
            let file = HSTRING::from(path.as_path());
            let info = OPENASINFO { pcszFile: PCWSTR(file.as_ptr()), pcszClass: PCWSTR::null(), oaifInFlags: OAIF_EXEC };
            // SAFETY: `file` lives until the dialog closes.
            unsafe { SHOpenWithDialog(owner(), &info) }
        },
        err,
    );
}

pub fn show_in_files(path: PathBuf, err: impl FnOnce(String) + Send + 'static) {
    run(
        // SAFETY: the identifier is freed exactly once.
        move || unsafe {
            let id = ILCreateFromPathW(&HSTRING::from(path.as_path()));
            if id.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            let res = SHOpenFolderAndSelectItems(id, None, 0);
            ILFree(Some(id));
            res
        },
        err,
    );
}

fn shell(verb: PCWSTR, target: &HSTRING) -> windows::core::Result<()> {
    // SAFETY: all strings are null-terminated and live during the call.
    let r = unsafe { ShellExecuteW(owner(), verb, target, None, None, SW_SHOWNORMAL) };
    // For historical compatibility, more than 32 means success.
    if r.0 as usize > 32 { Ok(()) } else { Err(windows::core::Error::from_thread()) }
}

pub fn open_url(url: String, err: impl FnOnce(String) + Send + 'static) {
    run(move || shell(w!("open"), &HSTRING::from(url)), err);
}

/// The file itself if Windows understands its format; otherwise a PNG copy.
fn plain_image(path: &Path, dir: Option<PathBuf>, name: &str, plain: &[&str]) -> Res<PathBuf> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if plain.contains(&ext.as_str()) {
        return Ok(path.to_owned());
    }
    let img = crate::decode::pixels(path)
        .map(|p| p.rgba)
        .or_else(|_| crate::decode::load(path, Some(3000)).map(|d| rgba(&d)))?;
    let dir = dir.ok_or("%APPDATA%")?;
    std::fs::create_dir_all(&dir).map_err(text)?;
    let out = dir.join(name);
    img.save(&out).map_err(text)?;
    Ok(out)
}

pub fn set_wallpaper(path: PathBuf, done: impl FnOnce() + Send + 'static, err: impl FnOnce(String) + Send + 'static) {
    run(
        move || {
            let file = plain_image(&path, config_dir(), "wallpaper.png", &["jpg", "jpeg", "png", "bmp"]).map_err(failure)?;
            // SAFETY: COM is initialized on this thread.
            unsafe {
                let w: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
                w.SetWallpaper(None, &HSTRING::from(file.as_path()))?;
            }
            done();
            Ok(())
        },
        err,
    );
}

/// Opens the Windows photo printing wizard.
pub fn print(path: PathBuf, err: impl FnOnce(String) + Send + 'static) {
    run(
        move || {
            let plain = ["jpg", "jpeg", "png", "bmp", "gif", "tif", "tiff"];
            let file = plain_image(&path, cache_dir(), "print.png", &plain).map_err(failure)?;
            shell(w!("print"), &HSTRING::from(file.as_path()))
        },
        err,
    );
}

/// Files copied in Explorer, one per line.
pub fn copied_files() -> Option<String> {
    // SAFETY: the clipboard is always closed and its data never leaves here.
    unsafe {
        OpenClipboard(owner()).ok()?;
        let files = GetClipboardData(CF_HDROP.0 as u32).ok().map(|h| {
            let drop = HDROP(h.0);
            let n = DragQueryFileW(drop, u32::MAX, None);
            let path = |i| {
                let mut buf = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                let len = DragQueryFileW(drop, i, Some(&mut buf)) as usize;
                String::from_utf16_lossy(&buf[..len])
            };
            (0..n).map(path).collect::<Vec<_>>().join("\n")
        });
        _ = CloseClipboard();
        files.filter(|f| !f.is_empty())
    }
}

const THEME_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");

/// Reports the system preferences, now and whenever they change.
pub fn follow_appearance(notify: impl Fn(Appearance) + Send + Sync + 'static) {
    std::thread::spawn(move || {
        // SAFETY: the pointers refer to local variables of the given size.
        unsafe {
            let mut key = HKEY::default();
            let watching = RegOpenKeyExW(HKEY_CURRENT_USER, THEME_KEY, None, KEY_READ | KEY_NOTIFY, &mut key).is_ok();
            loop {
                let (mut light, mut size) = (1u32, 4u32);
                let to = (&raw mut light).cast();
                let name = w!("AppsUseLightTheme");
                if RegGetValueW(HKEY_CURRENT_USER, THEME_KEY, name, RRF_RT_REG_DWORD, None, Some(to), Some(&mut size)).is_ok() {
                    notify(Appearance::Dark(light == 0));
                }
                let mut moves = BOOL(1);
                let flags = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
                if SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut moves).cast()), flags).is_ok() {
                    notify(Appearance::ReducedMotion(!moves.as_bool()));
                }
                // Sleeps until something changes under the key.
                if !watching || RegNotifyChangeKeyValue(key, false, REG_NOTIFY_CHANGE_LAST_SET, None, false).is_err() {
                    return;
                }
            }
        }
    });
}

/// Preferences and temporary file folders.
pub fn config_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Pane Viewer"))
}

pub fn cache_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Pane Viewer").join("Cache"))
}
