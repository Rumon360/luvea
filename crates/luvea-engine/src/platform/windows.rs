use crate::queue::Local;
use std::{
    ffi::OsString,
    fs::File,
    io,
    os::windows::{ffi::OsStrExt, fs::FileExt, io::AsRawHandle},
    path::Path,
};
use url::Url;
use windows::{
    Win32::{
        Foundation::{HANDLE, HLOCAL, LocalFree},
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
        Storage::FileSystem::{
            GetDiskFreeSpaceExW, GetVolumeInformationW, GetVolumePathNameW, MOVEFILE_WRITE_THROUGH,
            MoveFileExW,
        },
        System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_SPARSE, SystemInformation::GetLocalTime},
    },
    core::PCWSTR,
};

pub fn local_time() -> Local {
    // SAFETY: takes nothing and returns a plain value.
    let t = unsafe { GetLocalTime() };
    Local {
        day: days_since_1970(t.wYear.into(), t.wMonth.into(), t.wDay.into()),
        minute: u32::from(t.wHour) * 60 + u32::from(t.wMinute),
    }
}

/// For years after 1970, counting each year from March so that the leap day
/// comes last.
fn days_since_1970(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let months = (month + 9) % 12;
    365 * year + year / 4 - year / 100 + year / 400 + (153 * months + 2) / 5 + day - 719_469
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn blob(data: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(data.len()).map_err(io::Error::other)?,
        pbData: data.as_ptr().cast_mut(),
    })
}

/// Copies a buffer Windows allocated for us, then frees it.
///
/// # Safety
/// `out` must have been filled by a successful DPAPI call.
unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    unsafe {
        let copy = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        copy
    }
}

/// Encrypts data so only this Windows user can read it.
pub fn protect(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(
            &blob(data)?,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )?;
        Ok(take(out))
    }
}

pub fn unprotect(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(
            &blob(data)?,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )?;
        Ok(take(out))
    }
}

/// Bytes this user may still write in `dir`.
pub fn free_space(dir: &Path) -> io::Result<u64> {
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide(dir).as_ptr()), Some(&mut free), None, None)? };
    Ok(free)
}

/// FAT32 can't hold files of 4 GB or more.
pub fn is_fat32(dir: &Path) -> bool {
    let mut root = [0u16; 261];
    let mut name = [0u16; 32];
    unsafe {
        GetVolumePathNameW(PCWSTR(wide(dir).as_ptr()), &mut root).is_ok()
            && GetVolumeInformationW(
                PCWSTR(root.as_ptr()),
                None,
                None,
                None,
                None,
                Some(&mut name),
            )
            .is_ok()
            && String::from_utf16_lossy(&name).starts_with("FAT32")
    }
}

/// Lets late parts be written before early ones without filling the gap with
/// zeros. Drives that can't do this still work, only slower.
pub fn make_sparse(file: &File) {
    let mut returned = 0;
    let result = unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            FSCTL_SET_SPARSE,
            None,
            0,
            None,
            0,
            Some(&mut returned),
            None,
        )
    };
    if let Err(e) = result {
        tracing::debug!("sparse files unavailable: {e}");
    }
}

/// Tells SmartScreen and antivirus that the file came from the internet.
/// Drives without alternate streams can't store this, which is fine.
pub fn mark_from_web(path: &Path, source: &Url) {
    let mut stream = OsString::from(path);
    stream.push(":Zone.Identifier");
    let host = source.origin().ascii_serialization();
    let text = format!("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl={host}/\r\n");
    if let Err(e) = std::fs::write(stream, text) {
        tracing::warn!("could not mark the file as downloaded: {e}");
    }
}

/// Renames in one step, failing with `AlreadyExists` if the target is taken.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    unsafe {
        MoveFileExW(
            PCWSTR(wide(from).as_ptr()),
            PCWSTR(wide(to).as_ptr()),
            MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF))
}

pub fn write_at(file: &File, mut offset: u64, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        let n = file.seek_write(data, offset)?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        data = &data[n..];
        offset += n as u64;
    }
    Ok(())
}

pub fn read_at(file: &File, mut offset: u64, mut buf: &mut [u8]) -> io::Result<()> {
    while !buf.is_empty() {
        let n = file.seek_read(buf, offset)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        buf = &mut buf[n..];
        offset += n as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_days() {
        assert_eq!(days_since_1970(1970, 1, 1), 0);
        assert_eq!(days_since_1970(2000, 2, 29), 11_016);
        assert_eq!(days_since_1970(2027, 1, 1), 20_819);
    }

    #[test]
    fn protected_data_round_trips_and_is_unreadable() {
        let secret = b"session=very-secret-cookie";
        let sealed = protect(secret).unwrap();
        assert!(!sealed.windows(secret.len()).any(|w| w == secret));
        assert_eq!(unprotect(&sealed).unwrap(), secret);
        assert!(unprotect(b"junk").is_err());
    }
}
