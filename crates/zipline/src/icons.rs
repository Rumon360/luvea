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
        // `Assets` fails for names it doesn't have, so it goes second.
        let svg = match Extra.load(path)? {
            Some(svg) => svg,
            None => match Assets.load(path)? {
                Some(svg) => svg,
                None => return Ok(None),
            },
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::assets::IconNamed as _;

    #[test]
    fn finds_our_icons_and_the_components_icons() {
        for path in Extra.list("icons/").unwrap() {
            let svg = ZiplineAssets.load(&path).unwrap().expect("bundled");
            assert!(String::from_utf8_lossy(&svg).contains("stroke-width=\"2.25\""));
        }
        let check = gpui_kit::component::IconName::Check.path();
        assert!(ZiplineAssets.load(&check).unwrap().is_some());
    }
}
