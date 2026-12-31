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
        ArrowDown,
        ArrowUp,
        CircleAlert,
        CircleArrowUp,
        CircleCheck,
        CirclePause,
        CircleX,
        Clapperboard,
        Clock,
        Download,
        File,
        FileText,
        Folder,
        Gauge,
        Inbox,
        List,
        ListOrdered,
        ListX,
        LoaderCircle,
        Monitor,
        Moon,
        Music,
        Pause,
        Play,
        Plus,
        Search,
        Settings,
        Settings2,
        Square,
        Sun,
        TriangleAlert,
        X,
    ]
);

/// Luvea's logo, for use at 20px.
pub const LOGO: &str = "mark.png";

/// Luvea's icons first, then the ones the components need.
pub struct LuveaAssets;

impl AssetSource for LuveaAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == LOGO {
            return Ok(Some(include_bytes!("../assets/mark.png").into()));
        }
        // `Assets` fails for names it doesn't have, so it goes second.
        match Extra.load(path)? {
            Some(svg) => Ok(Some(svg)),
            None => Assets.load(path),
        }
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
            assert!(LuveaAssets.load(&path).unwrap().is_some());
        }
        let check = gpui_kit::component::IconName::Check.path();
        assert!(LuveaAssets.load(&check).unwrap().is_some());
    }
}
