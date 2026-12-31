//! Removing from the list and deleting files.

use crate::{downloads::Downloads, format, icons::Lucide, model::display_name, platform};
use gpui_kit::{
    App, AppContext as _, Entity, Window,
    component::{
        Icon, WindowExt as _,
        button::{Button, ButtonVariant},
        dialog::DialogButtonProps,
        notification::Notification,
    },
};
use luvea_engine::{DownloadId, DownloadInfo, QueueId, State};
use std::rc::Rc;

/// `“report.pdf”`, or `3 files` when there are several.
fn named(all: &[DownloadInfo], many: &str) -> String {
    match all {
        [one] => format!("“{}”", display_name(one)),
        _ => format::count(all.len(), many, many),
    }
}

fn ask(
    title: String,
    text: &'static str,
    button: &'static str,
    yes: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let yes = Rc::new(yes);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let yes = yes.clone();
        alert
            .title(title.clone())
            .description(text)
            .button_props(
                DialogButtonProps::default()
                    .ok_text(button)
                    .ok_variant(ButtonVariant::Danger)
                    .cancel_text("Cancel")
                    .show_cancel(true),
            )
            .on_ok(move |_, window, cx| {
                yes(window, cx);
                true
            })
    });
}

/// Finished downloads go at once and can come back. Unfinished ones would
/// lose their data, so those ask first.
pub fn remove(
    downloads: Entity<Downloads>,
    chosen: Vec<DownloadInfo>,
    window: &mut Window,
    cx: &mut App,
) {
    let ids: Vec<DownloadId> = chosen.iter().map(|d| d.id).collect();
    let unfinished: Vec<DownloadInfo> = (chosen.into_iter())
        .filter(|d| d.state != State::Finished)
        .collect();
    if !unfinished.is_empty() {
        ask(
            format!("Remove {}?", named(&unfinished, "unfinished downloads")),
            "The part already downloaded will be deleted. Finished files stay where they are.",
            "Remove",
            move |_, cx| downloads.update(cx, |d, cx| d.remove(ids.clone(), cx)),
            window,
            cx,
        );
        return;
    }

    downloads.update(cx, |d, cx| d.hide(&ids, cx));
    let text = match ids.len() {
        1 => "Removed from list. The file is still on your PC.".to_owned(),
        n => format!("{n} removed from list. The files are still on your PC."),
    };
    let (back, back_ids) = (downloads.clone(), ids.clone());
    window.push_notification(
        Notification::new()
            .message(text)
            .icon(Icon::new(Lucide::ListX))
            .action(move |_, _, cx| {
                let (downloads, ids) = (back.clone(), back_ids.clone());
                Button::new("undo")
                    .outline()
                    .label("Undo")
                    .on_click(cx.listener(move |note, _, window, cx| {
                        downloads.update(cx, |d, cx| d.unhide(&ids, cx));
                        note.dismiss(window, cx);
                    }))
            })
            .on_close(move |_, cx| {
                downloads.update(cx, |d, cx| {
                    let left = (ids.iter().copied())
                        .filter(|id| d.is_hidden(*id))
                        .collect();
                    d.remove(left, cx);
                });
            }),
        cx,
    );
}

pub fn delete_queue(downloads: Entity<Downloads>, id: QueueId, window: &mut Window, cx: &mut App) {
    let Some(q) = downloads.read(cx).queue(id) else {
        return;
    };
    ask(
        format!("Delete “{}”?", q.plan.name),
        "Downloads in it stay on your list, paused.",
        "Delete queue",
        move |_, cx| downloads.update(cx, |d, cx| d.remove_queue(id, cx)),
        window,
        cx,
    );
}

pub fn delete_files(
    downloads: Entity<Downloads>,
    chosen: Vec<DownloadInfo>,
    window: &mut Window,
    cx: &mut App,
) {
    let chosen: Vec<DownloadInfo> = (chosen.into_iter())
        .filter(|d| d.state == State::Finished)
        .collect();
    if chosen.is_empty() {
        return;
    }
    let yes = {
        let chosen = chosen.clone();
        move |window: &mut Window, cx: &mut App| {
            let ids: Vec<DownloadId> = chosen.iter().map(|d| d.id).collect();
            // Files that are already gone only need to leave the list.
            let files: Vec<_> = (chosen.iter())
                .filter_map(|d| Some(d.dir.join(d.name.as_ref()?)))
                .filter(|f| f.exists())
                .collect();
            let downloads = downloads.clone();
            let work = cx.background_spawn(async move { platform::recycle(&files) });
            window
                .spawn(cx, async move |cx| {
                    let result = work.await;
                    cx.update(|window, cx| match result {
                        Ok(()) => downloads.update(cx, |d, cx| d.remove(ids, cx)),
                        Err(e) => window.push_notification(
                            Notification::error(e.to_string())
                                .title("Unable to delete")
                                .autohide(false),
                            cx,
                        ),
                    })
                    .ok();
                })
                .detach();
        }
    };
    ask(
        format!("Delete {}?", named(&chosen, "files")),
        if chosen.len() == 1 {
            "It moves to the Recycle Bin and leaves the list."
        } else {
            "They move to the Recycle Bin and leave the list."
        },
        "Delete",
        yes,
        window,
        cx,
    );
}
