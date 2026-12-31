//! What the user chose, kept in one small file.

use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    Light,
    Dark,
    #[default]
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowPlace {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: Appearance,
    /// `None` means the Windows Downloads folder.
    pub folder: Option<PathBuf>,
    pub connections: u8,
    pub notify: bool,
    pub keep_running: bool,
    /// The "still running" message has been shown.
    pub told_about_tray: bool,
    pub window: Option<WindowPlace>,
    /// Bytes per second for all downloads together.
    pub speed_limit: Option<u64>,
    /// What the switch by the clock turns on.
    pub last_limit: u64,
    pub check_updates: bool,
    /// When the last check was answered, in seconds since 1970.
    pub checked_updates: Option<u64>,
    /// That check found a newer version.
    pub update_waiting: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            folder: None,
            connections: 8,
            notify: true,
            keep_running: true,
            told_about_tray: false,
            window: None,
            speed_limit: None,
            last_limit: 1024 * 1024,
            check_updates: true,
            checked_updates: None,
            update_waiting: false,
        }
    }
}

pub const CONNECTIONS: [u8; 5] = [1, 4, 8, 16, 32];

impl Settings {
    /// A missing or damaged file gives the defaults: settings must never stop
    /// the app from opening.
    pub fn load(path: &Path) -> Self {
        let mut s: Self = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        s.connections = s.connections.clamp(1, 32);
        s.speed_limit = s.speed_limit.filter(|l| *l > 0);
        s.last_limit = s.last_limit.max(1024);
        s
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        // Written beside and swapped in, so a crash can't leave half a file.
        let new = path.with_extension("json.new");
        fs::write(&new, serde_json::to_vec_pretty(self)?)?;
        fs::rename(new, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_missing_damaged_and_older_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert_eq!(Settings::load(&path), Settings::default());

        fs::write(&path, "{ not json").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());

        fs::write(&path, r#"{"appearance":"dark","connections":0,"gone":1}"#).unwrap();
        let s = Settings::load(&path);
        assert_eq!((s.appearance, s.connections), (Appearance::Dark, 1));
        assert!(s.notify);
    }

    #[test]
    fn saves_and_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let s = Settings {
            folder: Some("D:/Files".into()),
            notify: false,
            ..Settings::default()
        };
        s.save(&path).unwrap();
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
    }
}
