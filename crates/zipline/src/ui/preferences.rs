//! The settings dialog. Every change applies at once.

use super::add::{DIALOG_WIDTH, choose_folder, folder_row};
use crate::{
    app,
    icons::Lucide,
    model::Status,
    platform,
    settings::{Appearance, CONNECTIONS, Settings},
    theme,
};
use gpui_kit::{
    App, AppContext as _, Context, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        radio::{Radio, RadioGroup},
        switch::Switch,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};

const APPEARANCES: [(Appearance, &str, Lucide); 3] = [
    (Appearance::Light, "Light", Lucide::Sun),
    (Appearance::Dark, "Dark", Lucide::Moon),
    (Appearance::System, "System", Lucide::Monitor),
];

struct Preferences {
    starts_with_windows: bool,
    error: Option<SharedString>,
}

fn small(text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    div()
        .text_size(px(13.))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn group(title: &'static str, body: impl IntoElement) -> impl IntoElement {
    v_flex()
        .gap_2()
        .child(div().font_medium().child(title))
        .child(body)
}

fn toggle(
    label: &'static str,
    help: &'static str,
    on: bool,
    change: impl Fn(&mut Preferences, bool, &mut Context<Preferences>) + 'static,
    cx: &mut Context<Preferences>,
) -> impl IntoElement {
    h_flex()
        .gap_4()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(label)
                .child(small(help, cx)),
        )
        .child(
            Switch::new(label)
                .checked(on)
                .accessibility_label(label)
                .on_change(cx.listener(move |this, on: &bool, _, cx| {
                    change(this, *on, cx);
                    cx.notify();
                })),
        )
}

fn save(cx: &mut Context<Preferences>, change: impl FnOnce(&mut Settings)) {
    app::update_settings(cx, change);
    cx.notify();
}

impl Render for Preferences {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = app::settings(cx).clone();
        let folder = app::folder(cx);

        let theme = cx.theme();
        let (track, thumb, border) = (theme.muted, theme.background, theme.border);
        let themes = h_flex()
            .flex_none()
            .p(px(3.))
            .gap(px(2.))
            .rounded(theme.radius_lg)
            .bg(track)
            .children(APPEARANCES.map(|(choice, name, icon)| {
                let on = choice == s.appearance;
                Button::new(name)
                    .ghost()
                    .small()
                    .icon(Icon::new(icon))
                    .tooltip(name)
                    .toggled(on)
                    .border_1()
                    .when(on, |b| b.bg(thumb).border_color(border))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        save(cx, |s| s.appearance = choice);
                        theme::apply(choice, cx);
                    }))
            }));
        let connections = RadioGroup::horizontal("connections")
            .gap_6()
            .selected_index(CONNECTIONS.iter().position(|c| *c == s.connections))
            .children(
                CONNECTIONS.map(|c| Radio::new(("connections", c as usize)).label(c.to_string())),
            )
            .on_change(cx.listener(|_, ix: &usize, _, cx| {
                save(cx, |s| s.connections = CONNECTIONS[*ix]);
            }));
        let change = Button::new("folder").on_click(cx.listener(|_, _, _, cx| {
            choose_folder(cx, |_: &mut Self, folder, cx| {
                save(cx, |s| s.folder = Some(folder));
            });
        }));
        let switches = v_flex()
            .gap_4()
            .child(toggle(
                "Show notifications",
                "When a download finishes or stops while Zipline is in the background.",
                s.notify,
                |_, on, cx| save(cx, |s| s.notify = on),
                cx,
            ))
            .child(toggle(
                "Keep running when the window closes",
                "Downloads continue, and Zipline stays by the clock.",
                s.keep_running,
                |_, on, cx| save(cx, |s| s.keep_running = on),
                cx,
            ))
            .child(toggle(
                "Start with Windows",
                "Opens by the clock, without a window.",
                self.starts_with_windows,
                |this, on, _| {
                    this.error = platform::set_start_with_windows(on)
                        .err()
                        .map(|e| format!("Windows didn't allow the change. {e}").into());
                    this.starts_with_windows = platform::starts_with_windows();
                },
                cx,
            ));

        v_flex()
            .pt_2()
            .text_size(px(14.))
            .gap_6()
            .child(
                h_flex()
                    .justify_between()
                    .child(div().font_medium().child("Theme"))
                    .child(themes),
            )
            .child(group("Save files to", folder_row(&folder, change, cx)))
            .child(group(
                "Connections per download",
                v_flex().gap_2().child(connections).child(small(
                    "More can be faster, but some sites refuse it. Used for new downloads.",
                    cx,
                )),
            ))
            .child(switches)
            .when_some(self.error.clone(), |v, e| {
                let red = theme::pill(Status::Failed(""), cx).text;
                v.child(div().text_size(px(13.)).text_color(red).child(e))
            })
            .child(small(
                concat!(
                    "Zipline ",
                    env!("CARGO_PKG_VERSION"),
                    ". Free and open source."
                ),
                cx,
            ))
    }
}

pub fn open(window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let view = cx.new(|_| Preferences {
        starts_with_windows: platform::starts_with_windows(),
        error: None,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Settings")
            .w(px(DIALOG_WIDTH))
            .child(view.clone())
    });
}
