//! What a new version brings, and the button that installs it.

use super::add::{DIALOG_WIDTH, error_note, note};
use crate::{
    app::Luvea,
    downloads::Downloads,
    format,
    update::{self, Install, Note, Updates},
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Window,
    component::{
        ActiveTheme as _, Disableable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        progress::Progress,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use luvea_engine::State;

struct Offer {
    updates: Entity<Updates>,
    downloads: Entity<Downloads>,
    can_install: bool,
}

impl Offer {
    /// What installing does to downloads that are running.
    fn warning(&self, cx: &App) -> String {
        let rows = self.downloads.read(cx).rows();
        let lost = (rows.iter())
            .filter(|d| d.state == State::Active && d.resumable == Some(false))
            .count();
        let calm = "Luvea closes, updates and opens again. Downloads carry on after that.";
        match lost {
            0 => calm.into(),
            n => format!(
                "Luvea closes, updates and opens again. {} can't be paused and will start from the beginning.",
                format::count(n, "active download", "active downloads")
            ),
        }
    }
}

impl Render for Offer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let updates = self.updates.read(cx);
        let notes = updates.found().map(|r| r.notes.clone()).unwrap_or_default();
        let lines = notes.into_iter().map(|n| match n {
            Note::Text(text) => div().child(text),
            Note::Point(text) => h_flex()
                .items_start()
                .gap_2()
                .child(div().flex_none().text_color(muted).child("•"))
                .child(div().flex_1().min_w_0().child(text)),
        });
        let state = match updates.install_state() {
            Install::No if self.can_install => note(self.warning(cx), muted).into_any_element(),
            Install::No => note(
                "This copy wasn't put here by the installer, so download the new one yourself.",
                muted,
            )
            .into_any_element(),
            Install::Downloading(share) => v_flex()
                .gap_2()
                .child(
                    Progress::new("update-progress")
                        .value(share * 100.)
                        .accessibility_label("Downloading the update"),
                )
                .child(note(
                    format!("Downloading the update, {}%", (share * 100.) as u8),
                    muted,
                ))
                .into_any_element(),
            Install::Starting => note("Starting the installer…", muted).into_any_element(),
            Install::Failed(why) => error_note(why.clone().into(), cx).into_any_element(),
        };
        v_flex()
            .pt_2()
            .gap_5()
            .text_size(px(14.))
            .child(v_flex().gap_2().children(lines))
            // As tall as the progress, so the buttons don't move under the mouse.
            .child(div().min_h(px(36.)).child(state))
    }
}

/// Closing it in any way stops the update, unless the installer has started.
pub fn open(window: &mut Window, cx: &mut App) {
    let app = cx.global::<Luvea>();
    let (updates, downloads) = (app.updates.clone(), app.downloads.clone());
    let Some(version) = updates.read(cx).found().map(|r| r.version) else {
        return;
    };
    if window.has_active_dialog(cx) {
        return;
    }
    let can_install = update::can_install();
    let view = cx.new(|cx| {
        cx.observe(&updates, |_, _, cx| cx.notify()).detach();
        Offer {
            updates: updates.clone(),
            downloads,
            can_install,
        }
    });
    window.open_dialog(cx, move |dialog, _, cx| {
        let state = updates.read(cx).install_state().clone();
        let busy = matches!(state, Install::Downloading(_) | Install::Starting);
        let updates = updates.clone();
        let main = if can_install {
            Button::new("install-update")
                .label(match state {
                    Install::Failed(_) => "Try again",
                    _ => "Update now",
                })
                .disabled(busy)
                .on_click(move |_, _, cx| updates.update(cx, Updates::install))
        } else {
            Button::new("get-update")
                .label("Open download page")
                .on_click(|_, window, cx| {
                    cx.open_url(update::PAGE);
                    window.close_dialog(cx);
                })
        };
        dialog
            .title(format!("Luvea {version} is available"))
            .w(px(DIALOG_WIDTH))
            .overlay_closable(!busy)
            .child(view.clone())
            .on_close(|_, _, cx| update::cancel(cx))
            .footer(
                h_flex()
                    .w_full()
                    .gap_2()
                    .when(can_install, |f| {
                        f.child(
                            Button::new("update-page")
                                .ghost()
                                .label("Read more")
                                .on_click(|_, _, cx| cx.open_url(update::PAGE)),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("update-later")
                            .outline()
                            .label(if busy { "Cancel" } else { "Later" })
                            .disabled(state == Install::Starting)
                            // `on_close` isn't called for this way out.
                            .on_click(|_, window, cx| {
                                update::cancel(cx);
                                window.close_dialog(cx);
                            }),
                    )
                    .child(main.primary()),
            )
    });
}
