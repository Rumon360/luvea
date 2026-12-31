//! Everything on screen.

mod add;
mod confirm;
mod details;
mod limits;
mod preferences;
mod queues;
mod table;
mod update;
pub mod window;

use gpui_kit::{App, FontFeatures, KeyBinding, Styled, actions};
use std::sync::Arc;

actions!(
    luvea,
    [
        Add,
        PasteLinks,
        Resume,
        Pause,
        Restart,
        Open,
        OpenFolder,
        CopyLink,
        RefreshLink,
        Remove,
        DeleteFile,
        SelectAll,
        Find,
        OpenSettings,
        CloseDetails,
    ]
);

pub const CONTEXT: &str = "Luvea";

pub fn init(cx: &mut App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("ctrl-n", Add, c),
        KeyBinding::new("ctrl-v", PasteLinks, c),
        KeyBinding::new("ctrl-a", SelectAll, c),
        KeyBinding::new("ctrl-f", Find, c),
        KeyBinding::new("ctrl-,", OpenSettings, c),
        KeyBinding::new("ctrl-c", CopyLink, c),
        KeyBinding::new("enter", Open, c),
        KeyBinding::new("ctrl-enter", OpenFolder, c),
        KeyBinding::new("delete", Remove, c),
        KeyBinding::new("shift-delete", DeleteFile, c),
    ]);
}

/// Digits of equal width, so changing numbers don't shake.
pub trait Tabular: Styled + Sized {
    fn tabular(self) -> Self {
        self.font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
    }
}

impl<T: Styled> Tabular for T {}
