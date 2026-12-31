//! The `.luvea` file that holds a download until it is finished.

use crate::{
    error::{Failure, FailureKind},
    filename::numbered,
    platform,
};
use std::{
    fs::{File, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};
use url::Url;

const SUFFIX: &str = ".luvea";
/// Used up to 0.1.0, when the app was called Zipline.
const OLD_SUFFIX: &str = ".zipline";
const FAT32_LIMIT: u64 = u32::MAX as u64;

#[derive(Debug)]
pub struct PartFile {
    file: Arc<File>,
    dir: PathBuf,
    name: String,
}

/// Writes anywhere in the file. Safe to use from many threads at once.
pub struct Writer(Arc<File>);

impl Writer {
    pub fn write_at(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        platform::write_at(&self.0, offset, data)
    }
}

/// Where `name` is kept until it is finished. A download that an older version
/// started stays in the file it has.
pub fn part_path(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(format!("{name}{SUFFIX}"));
    let old = dir.join(format!("{name}{OLD_SUFFIX}"));
    if !path.exists() && old.exists() {
        old
    } else {
        path
    }
}

impl PartFile {
    /// Creates the file under the first free variant of `name`. The variant
    /// used is available from [`PartFile::name`].
    pub fn create(dir: &Path, name: &str, total: Option<u64>) -> Result<Self, Failure> {
        std::fs::create_dir_all(dir)?;
        if let Some(total) = total {
            if total > FAT32_LIMIT && platform::is_fat32(dir) {
                return Err(Failure::new(
                    FailureKind::Disk,
                    "This drive can't hold files over 4 GB. Choose a folder on another drive.",
                ));
            }
            if platform::free_space(dir).is_ok_and(|free| free < total) {
                return Err(Failure::new(
                    FailureKind::DiskFull,
                    "There isn't enough space for this file. Free some space or choose another folder.",
                ));
            }
        }
        for n in 0..10_000 {
            let name = if n == 0 {
                name.to_owned()
            } else {
                numbered(name, n)
            };
            if dir.join(&name).exists() {
                continue;
            }
            // `create_new` is atomic, so two downloads can't pick one name.
            match open().create_new(true).open(part_path(dir, &name)) {
                Ok(file) => {
                    if let Some(total) = total {
                        platform::make_sparse(&file);
                        file.set_len(total)?;
                    }
                    return Ok(Self {
                        file: Arc::new(file),
                        dir: dir.to_owned(),
                        name,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        Err(Failure::new(
            FailureKind::Disk,
            "Too many files with this name. Choose another name.",
        ))
    }

    /// Opens an existing file, checking that it still has the expected size.
    pub fn reopen(dir: &Path, name: &str, total: Option<u64>) -> Result<Self, Failure> {
        let file = open().open(part_path(dir, name))?;
        if let Some(total) = total
            && file.metadata()?.len() != total
        {
            return Err(Failure::new(
                FailureKind::Disk,
                "The partly downloaded file was changed by another program. Restart the download.",
            ));
        }
        Ok(Self {
            file: Arc::new(file),
            dir: dir.to_owned(),
            name: name.to_owned(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// A handle for writing from another thread.
    pub fn writer(&self) -> Writer {
        Writer(self.file.clone())
    }

    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        platform::read_at(&self.file, offset, buf)
    }

    pub fn sync(&self) -> io::Result<()> {
        self.file.sync_data()
    }

    /// Moves the file to its final name and returns that name. An existing
    /// file is never replaced. `announce` hears each name before it is tried.
    pub fn finish(
        &self,
        source: &Url,
        announce: impl Fn(&str) -> Result<(), Failure>,
    ) -> Result<String, Failure> {
        self.file.sync_all()?;
        let part = part_path(&self.dir, &self.name);
        // Marked before it gets its real name, so it's never seen unmarked.
        platform::mark_from_web(&part, source);
        for n in 0..10_000 {
            let name = if n == 0 {
                self.name.clone()
            } else {
                numbered(&self.name, n)
            };
            if self.dir.join(&name).exists() {
                continue;
            }
            announce(&name)?;
            match platform::rename_new(&part, &self.dir.join(&name)) {
                Ok(()) => return Ok(name),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        Err(Failure::new(
            FailureKind::Disk,
            "Too many files with this name. Rename some, then resume.",
        ))
    }
}

fn open() -> OpenOptions {
    let mut o = OpenOptions::new();
    o.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Read and delete sharing: others may look or rename, not write.
        o.share_mode(0x1 | 0x4);
    }
    o
}

/// The path of the Mark of the Web stream.
#[cfg(all(test, windows))]
fn zone_stream(path: &Path) -> std::ffi::OsString {
    let mut s = std::ffi::OsString::from(path);
    s.push(":Zone.Identifier");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url() -> Url {
        Url::parse("https://user:pw@x.test/a.bin?token=secret").unwrap()
    }

    #[test]
    fn same_name_twice_gives_two_files() {
        let d = tempfile::tempdir().unwrap();
        let a = PartFile::create(d.path(), "a.bin", Some(4)).unwrap();
        let b = PartFile::create(d.path(), "a.bin", Some(4)).unwrap();
        assert_eq!((a.name(), b.name()), ("a.bin", "a (1).bin"));
    }

    #[test]
    fn continues_a_file_from_before_the_rename() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.bin.zipline"), [7; 10]).unwrap();
        // A new download must not take over the older one's name.
        let new = PartFile::create(d.path(), "a.bin", Some(10)).unwrap();
        assert_eq!(new.name(), "a (1).bin");

        let old = PartFile::reopen(d.path(), "a.bin", Some(10)).unwrap();
        assert_eq!(old.finish(&url(), |_| Ok(())).unwrap(), "a.bin");
        assert_eq!(std::fs::read(d.path().join("a.bin")).unwrap(), [7; 10]);
        assert!(!d.path().join("a.bin.zipline").exists());
    }

    #[test]
    fn writes_in_any_order_then_finishes_marked() {
        let d = tempfile::tempdir().unwrap();
        let f = PartFile::create(d.path(), "a.bin", Some(6)).unwrap();
        f.writer().write_at(3, b"def").unwrap();
        f.writer().write_at(0, b"abc").unwrap();
        assert_eq!(f.finish(&url(), |_| Ok(())).unwrap(), "a.bin");
        let path = d.path().join("a.bin");
        assert_eq!(std::fs::read(&path).unwrap(), b"abcdef");
        assert!(!part_path(d.path(), "a.bin").exists());
        #[cfg(windows)]
        {
            let zone = std::fs::read_to_string(zone_stream(&path)).unwrap();
            assert!(zone.contains("ZoneId=3"));
            assert!(!zone.contains("secret") && !zone.contains("pw"));
        }
    }

    #[test]
    fn finishing_never_replaces_a_file() {
        let d = tempfile::tempdir().unwrap();
        let f = PartFile::create(d.path(), "a.bin", Some(3)).unwrap();
        f.writer().write_at(0, b"new").unwrap();
        std::fs::write(d.path().join("a.bin"), "mine").unwrap();
        assert_eq!(f.finish(&url(), |_| Ok(())).unwrap(), "a (1).bin");
        assert_eq!(std::fs::read(d.path().join("a.bin")).unwrap(), b"mine");
        assert_eq!(std::fs::read(d.path().join("a (1).bin")).unwrap(), b"new");
    }

    #[cfg(windows)]
    #[test]
    fn refuses_what_cannot_fit() {
        let d = tempfile::tempdir().unwrap();
        let e = PartFile::create(d.path(), "a.bin", Some(1 << 60)).unwrap_err();
        assert_eq!(e.kind, FailureKind::DiskFull);
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
    }

    #[test]
    fn reopen_notices_a_changed_file() {
        let d = tempfile::tempdir().unwrap();
        drop(PartFile::create(d.path(), "a.bin", Some(8)).unwrap());
        assert!(PartFile::reopen(d.path(), "a.bin", Some(8)).is_ok());
        assert!(PartFile::reopen(d.path(), "a.bin", Some(9)).is_err());
        assert!(PartFile::reopen(d.path(), "b.bin", Some(8)).is_err());
    }
}
