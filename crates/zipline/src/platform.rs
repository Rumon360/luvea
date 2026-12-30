//! The few things that need Windows directly.

use anyhow::{Result, bail};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0},
        System::{
            Com::CoTaskMemFree,
            Registry::{
                HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
                RegSetKeyValueW,
            },
            Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject},
        },
        UI::{
            Shell::{
                FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
                FOF_WANTNUKEWARNING, FOLDERID_Downloads, FOLDERID_LocalAppData, KF_FLAG_DEFAULT,
                SHFILEOPSTRUCTW, SHFileOperationW, SHGetKnownFolderPath,
            },
            WindowsAndMessaging::{
                ASFW_ANY, AllowSetForegroundWindow, MB_ICONERROR, MB_OK, MessageBoxW,
                SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
                SystemParametersInfoW,
            },
        },
    },
    core::{BOOL, GUID, HSTRING, PCWSTR, w},
};

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: the returned string is read once and freed, as documented.
    unsafe {
        let text = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = text.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(text.0 as _));
        path
    }
}

pub fn downloads_folder() -> PathBuf {
    known_folder(&FOLDERID_Downloads).unwrap_or_else(|| "C:\\".into())
}

/// Where the list and settings live. `ZIPLINE_DATA` replaces it for tests.
pub fn data_folder() -> PathBuf {
    std::env::var_os("ZIPLINE_DATA").map_or_else(
        || {
            known_folder(&FOLDERID_LocalAppData)
                .unwrap_or_else(std::env::temp_dir)
                .join("Zipline")
        },
        PathBuf::from,
    )
}

/// Moves files to the Recycle Bin. Windows asks first when a drive has none.
pub fn recycle(files: &[PathBuf]) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    let mut list: Vec<u16> = Vec::new();
    for f in files {
        list.extend(f.as_os_str().encode_wide());
        list.push(0);
    }
    list.push(0);
    let flags =
        FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING;
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(list.as_ptr()),
        fFlags: flags.0 as u16,
        ..Default::default()
    };
    // SAFETY: `list` is double-null-terminated and outlives the call.
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 || op.fAnyOperationsAborted.as_bool() {
        bail!("The file is still there. Close any app that is using it, then try again.");
    }
    Ok(())
}

/// For when Zipline can't open at all and has no window to say so.
pub fn alert(text: &str) {
    // SAFETY: both strings live through the call.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            w!("Zipline"),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub fn animations_enabled() -> bool {
    let mut on = BOOL(1);
    // SAFETY: this query writes one BOOL to the pointer.
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&raw mut on as _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok();
    }
    on.as_bool()
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

pub fn starts_with_windows() -> bool {
    // SAFETY: only asks whether the value exists.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            w!("Zipline"),
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
        .is_ok()
    }
}

pub fn set_start_with_windows(on: bool) -> Result<()> {
    // SAFETY: the value is a null-terminated string of the given length.
    unsafe {
        if on {
            let exe = std::env::current_exe()?;
            let text = HSTRING::from(format!("\"{}\" --hidden", exe.display()));
            let bytes = (text.len() + 1) * 2;
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                w!("Zipline"),
                REG_SZ.0,
                Some(text.as_ptr() as _),
                bytes as u32,
            )
            .ok()?;
        } else if starts_with_windows() {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, w!("Zipline")).ok()?;
        }
    }
    Ok(())
}

/// The one running Zipline for this data folder.
pub struct Instance(HANDLE);

// SAFETY: an event handle may be used from any thread.
unsafe impl Send for Instance {}

impl Instance {
    /// `None` when Zipline already runs. That one is asked to show itself.
    pub fn claim(data: &Path) -> Result<Option<Self>> {
        let mut hash = DefaultHasher::new();
        data.to_string_lossy().to_lowercase().hash(&mut hash);
        let name = HSTRING::from(format!("Local\\Zipline-{:x}", hash.finish()));
        // SAFETY: plain event calls with a valid name. The handle is kept
        // for the life of the process.
        unsafe {
            let event = CreateEventW(None, false, false, &name)?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                // Lets the running one come to the front.
                AllowSetForegroundWindow(ASFW_ANY).ok();
                SetEvent(event)?;
                return Ok(None);
            }
            Ok(Some(Self(event)))
        }
    }

    pub fn on_open(self, open: impl Fn() + Send + 'static) {
        std::thread::Builder::new()
            .name("instance".into())
            .stack_size(64 * 1024)
            .spawn(move || {
                let this = self;
                // SAFETY: the handle is owned by `this`.
                while unsafe { WaitForSingleObject(this.0, INFINITE) } == WAIT_OBJECT_0 {
                    open();
                }
            })
            .ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_instance_wakes_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let first = Instance::claim(dir.path()).unwrap().expect("first");
        let (tx, rx) = std::sync::mpsc::channel();
        first.on_open(move || tx.send(()).unwrap());
        assert!(Instance::claim(dir.path()).unwrap().is_none());
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        // Another data folder is another Zipline.
        let other = tempfile::tempdir().unwrap();
        assert!(Instance::claim(other.path()).unwrap().is_some());
    }

    #[test]
    fn recycling_a_missing_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(recycle(&[dir.path().join("missing.bin")]).is_err());
        assert!(recycle(&[]).is_ok());
    }

    #[test]
    fn finds_the_downloads_folder() {
        assert!(downloads_folder().is_absolute());
    }
}
