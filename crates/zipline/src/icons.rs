//! Lucide icons. Only the ones in use are built into the program.

use gpui_kit::{
    AssetSource, Result, SharedString,
    assets::{Assets, icon_assets},
};
use std::borrow::Cow;

pub use gpui_kit::assets::IconName as Lucide;

icon_assets!(
    Extra,
    [
        AppWindow,
        Archive,
        CircleAlert,
        CircleCheck,
        CirclePause,
        CircleX,
        Clapperboard,
        ClipboardCopy,
        Download,
        File,
        FileText,
        Folder,
        FolderOpen,
        Inbox,
        Link,
        List,
        ListX,
        LoaderCircle,
        Music,
        Pause,
        Play,
        Plus,
        RefreshCw,
        RotateCcw,
        Search,
        Settings,
        SquareArrowOutUpRight,
        Trash,
        TriangleAlert,
        X,
    ]
);

/// Zipline's icons first, then the ones the components need.
pub struct ZiplineAssets;

impl AssetSource for ZiplineAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let Some(svg) = Extra.load(path)?.or(Assets.load(path)?) else {
            return Ok(None);
        };
        // Lucide draws 2px lines on a 24px grid, which is a thin 1.33px at
        // the 16px used here. 2.25 gives the 1.5px that suits the text.
        Ok(Some(match std::str::from_utf8(&svg) {
            Ok(text) => text
                .replace("stroke-width=\"2\"", "stroke-width=\"2.25\"")
                .into_bytes()
                .into(),
            Err(_) => svg,
        }))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut all = Extra.list(path)?;
        all.extend(Assets.list(path)?);
        Ok(all)
    }
}
