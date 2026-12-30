//! Zipline's light and dark themes: shadcn's neutral palette, with the pairs
//! that were too faint to read corrected.

use crate::{model::Status, settings::Appearance};
use gpui_kit::{
    App, Hsla, WindowAppearance,
    component::{ActiveTheme as _, Theme, ThemeMode, ThemeRegistry},
    rgb,
};

const THEMES: &str = include_str!("../assets/theme.json");
/// Geist in the three weights the app uses. Windows doesn't come with it.
const FONTS: [&[u8]; 3] = [
    include_bytes!("../assets/fonts/Geist-Regular.ttf"),
    include_bytes!("../assets/fonts/Geist-Medium.ttf"),
    include_bytes!("../assets/fonts/Geist-SemiBold.ttf"),
];

pub fn init(cx: &mut App) {
    // Without it, Windows picks a font of its own.
    if let Err(e) = cx.text_system().add_fonts(FONTS.map(Into::into).to_vec()) {
        tracing::error!("can't load the font: {e:#}");
    }
    ThemeRegistry::global_mut(cx)
        .load_themes_from_str(THEMES)
        .expect("the bundled theme is valid");
    let themes = ThemeRegistry::global(cx).themes();
    let light = themes["Zipline Light"].clone();
    let dark = themes["Zipline Dark"].clone();
    let theme = Theme::global_mut(cx);
    theme.light_theme = light;
    theme.dark_theme = dark;
}

pub fn apply(appearance: Appearance, cx: &mut App) {
    let dark = match appearance {
        Appearance::Light => false,
        Appearance::Dark => true,
        Appearance::System => matches!(
            cx.window_appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
    };
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, None, cx);
}

/// Text and fill of a status pill.
#[derive(Clone, Copy)]
pub struct Pill {
    pub text: Hsla,
    pub fill: Hsla,
}

/// Each colour has one meaning: green finished, red failed, amber needs
/// attention, grey everything else.
pub fn pill(status: Status, cx: &App) -> Pill {
    pill_colors(status, cx.theme().mode.is_dark())
}

fn pill_colors(status: Status, dark: bool) -> Pill {
    let (text, fill) = match (status, dark) {
        (Status::Finished, false) => (0x166534, 0xdcfce7),
        (Status::Finished, true) => (0x4ade80, 0x0f2e1a),
        (Status::Failed(_), false) => (0xb91c1c, 0xfee2e2),
        (Status::Failed(_), true) => (0xf87171, 0x3b1212),
        (Status::Attention(_), false) => (0x854d0e, 0xfef9c3),
        (Status::Attention(_), true) => (0xfacc15, 0x33260a),
        (_, false) => (0x525252, 0xf0f0f0),
        (_, true) => (0xb4b4b4, 0x262626),
    };
    Pill {
        text: rgb(text).into(),
        fill: rgb(fill).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Rgba, TestAppContext};

    fn over(top: Hsla, under: Hsla) -> Rgba {
        let (t, u) = (Rgba::from(top), Rgba::from(under));
        let mix = |t: f32, u: f32, a: f32| t * a + u * (1. - a);
        Rgba {
            r: mix(t.r, u.r, t.a),
            g: mix(t.g, u.g, t.a),
            b: mix(t.b, u.b, t.a),
            a: 1.,
        }
    }

    /// WCAG 2 contrast ratio.
    fn contrast(top: Hsla, under: Hsla) -> f32 {
        fn light(c: Rgba) -> f32 {
            let l = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * l(c.r) + 0.7152 * l(c.g) + 0.0722 * l(c.b)
        }
        let (a, b) = (light(over(top, under)), light(over(under, under)));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[gpui_kit::test]
    fn every_pair_is_readable(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
            let mut bad = Vec::new();
            for choice in [Appearance::Light, Appearance::Dark] {
                apply(choice, cx);
                let t = cx.theme();
                // The theme file ignores names it doesn't know.
                assert_eq!(t.font_family, "Geist");
                // The selection is see-through, so measure what is seen.
                let selected = over(t.table_active, t.table).into();
                assert!(contrast(selected, t.table) > 1.15, "selection is invisible");
                assert_eq!(t.mode.is_dark(), choice == Appearance::Dark);
                let text = [
                    ("text", t.foreground, t.background),
                    ("text on sidebar", t.sidebar_foreground, t.sidebar),
                    (
                        "selected sidebar item",
                        t.sidebar_accent_foreground,
                        t.sidebar_accent,
                    ),
                    ("muted on sidebar", t.muted_foreground, t.sidebar),
                    (
                        "muted on selected item",
                        t.muted_foreground,
                        t.sidebar_accent,
                    ),
                    ("muted", t.muted_foreground, t.background),
                    ("muted on muted", t.muted_foreground, t.muted),
                    ("muted on title bar", t.muted_foreground, t.title_bar),
                    ("muted on popover", t.muted_foreground, t.popover),
                    ("table heading", t.table_head_foreground, t.table_head),
                    ("text on hovered row", t.foreground, t.table_hover),
                    ("muted on hovered row", t.muted_foreground, t.table_hover),
                    ("text on selected row", t.foreground, selected),
                    ("muted on selected row", t.muted_foreground, selected),
                    ("popover", t.popover_foreground, t.popover),
                    ("primary button", t.primary_foreground, t.primary),
                    ("secondary button", t.secondary_foreground, t.secondary),
                    ("danger button", t.danger_foreground, t.danger),
                    ("success", t.success_foreground, t.success),
                    ("warning", t.warning_foreground, t.warning),
                    ("link", t.link, t.background),
                ];
                let lines = [
                    ("focus ring", t.ring, t.background),
                    ("focus ring on sidebar", t.ring, t.sidebar),
                    ("progress", t.progress_bar, t.muted),
                ];
                let mut check = |name: &str, a, b, need: f32| {
                    let got = contrast(a, b);
                    if got < need {
                        bad.push(format!("{choice:?} {name}: {got:.2}, needs {need}"));
                    }
                };
                for (name, a, b) in text {
                    check(name, a, b, 4.5);
                }
                for (name, a, b) in lines {
                    check(name, a, b, 3.0);
                }
                for s in [
                    Status::Finished,
                    Status::Paused,
                    Status::Failed(""),
                    Status::Attention(""),
                ] {
                    let p = pill_colors(s, choice == Appearance::Dark);
                    check(&format!("{s:?} pill"), p.text, p.fill, 4.5);
                }
            }
            assert!(bad.is_empty(), "too faint:\n{}", bad.join("\n"));
        });
    }
}
