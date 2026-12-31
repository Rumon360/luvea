//! The "Add downloads" and "Refresh link" dialogs.

use super::queues;
use crate::{
    app,
    downloads::Downloads,
    icons::Lucide,
    model::{Status, clipboard_links, display_name, read_links},
    theme,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, Hsla, IntoElement, ParentElement as _,
    PathPromptOptions, Render, SharedString, Styled as _, Subscription, WeakEntity, Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        menu::{DropdownMenu as _, PopupMenuItem},
        radio::{Radio, RadioGroup},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use luvea_engine::{DownloadId, MAIN, NewDownload, QueueId, RequestDetails, clean_file_name};
use std::{
    cell::Cell,
    path::{Path, PathBuf},
};

pub const DIALOG_WIDTH: f32 = 520.;

pub fn field(label: &'static str, input: impl IntoElement) -> impl IntoElement {
    v_flex()
        .gap_1p5()
        .child(div().text_size(px(13.)).font_medium().child(label))
        .child(input)
}

pub fn note(text: impl Into<SharedString>, color: Hsla) -> impl IntoElement {
    div()
        .text_size(px(13.))
        .text_color(color)
        .child(text.into())
}

pub fn error_note(text: SharedString, cx: &App) -> impl IntoElement {
    note(text, theme::pill(Status::Failed(""), cx).text)
}

fn clipboard(cx: &App) -> Option<String> {
    clipboard_links(&cx.read_from_clipboard()?.text()?)
}

pub fn buttons(primary: Button, submit: impl Fn(&mut App) -> bool + 'static) -> impl IntoElement {
    h_flex()
        .w_full()
        .justify_end()
        .gap_2()
        .child(
            Button::new("cancel")
                .outline()
                .label("Cancel")
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
        .child(primary.primary().on_click(move |_, window, cx| {
            if submit(cx) {
                window.close_dialog(cx);
            }
        }))
}

/// Asks Windows for a folder and hands it to the view.
pub fn choose_folder<V: 'static>(
    cx: &mut Context<V>,
    chosen: impl FnOnce(&mut V, PathBuf, &mut Context<V>) + 'static,
) {
    let answer = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Choose folder".into()),
    });
    cx.spawn(async move |this: WeakEntity<V>, cx| {
        if let Ok(Ok(Some(paths))) = answer.await
            && let Some(folder) = paths.into_iter().next()
        {
            this.update(cx, |this, cx| chosen(this, folder, cx)).ok();
        }
    })
    .detach();
}

pub fn folder_row(folder: &Path, change: Button, cx: &App) -> impl IntoElement {
    let t = cx.theme();
    h_flex()
        .gap_2()
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .h_8()
                .px_3()
                .gap_2()
                .rounded(t.radius)
                .bg(t.muted)
                .child(
                    Icon::new(Lucide::Folder)
                        .small()
                        .flex_none()
                        .text_color(t.muted_foreground),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(folder.display().to_string()),
                ),
        )
        .child(change.outline().label("Change"))
}

struct AddForm {
    downloads: Entity<Downloads>,
    links: Entity<TextareaState>,
    name: Entity<InputState>,
    folder: PathBuf,
    /// Where it waits, unless it starts now.
    queue: Option<QueueId>,
    error: Option<SharedString>,
    _changes: Subscription,
}

impl AddForm {
    fn new(
        downloads: Entity<Downloads>,
        queue: Option<QueueId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filled = clipboard(cx).unwrap_or_default();
        let links = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(4)
                .placeholder("https://example.com/file.zip")
                .default_value(filled)
        });
        let name =
            cx.new(|cx| InputState::new(window, cx).placeholder("Use the name from the site"));
        let changes = cx.subscribe(&links, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.error = None;
                cx.notify();
            }
        });
        Self {
            downloads,
            links,
            name,
            folder: app::folder(cx),
            queue,
            error: None,
            _changes: changes,
        }
    }

    fn fail(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) -> bool {
        self.error = Some(text.into());
        cx.notify();
        false
    }

    /// Now, or in which queue.
    fn when(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let choice = RadioGroup::horizontal("when")
            .gap_6()
            .selected_index(Some(usize::from(self.queue.is_some())))
            .children([
                Radio::new("now").label("Start now"),
                Radio::new("later").label("Add to queue"),
            ])
            .on_change(cx.listener(|this, ix: &usize, _, cx| {
                this.queue = (*ix == 1).then_some(this.queue.unwrap_or(MAIN));
                cx.notify();
            }));
        let all = self.downloads.read(cx).queues();
        let chosen = self.queue.and_then(|id| all.iter().find(|q| q.id == id));
        let pick = chosen.filter(|_| all.len() > 1).map(|q| {
            let queues: Vec<_> = all.iter().map(|q| (q.id, q.plan.name.clone())).collect();
            let (form, current) = (cx.entity().downgrade(), q.id);
            Button::new("queue")
                .outline()
                .small()
                .label(q.plan.name.clone())
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, _| {
                    queues.iter().fold(menu, |menu, (id, name)| {
                        let (form, id) = (form.clone(), *id);
                        menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(id == current)
                                .on_click(move |_, _, cx| {
                                    form.update(cx, |f, cx| {
                                        f.queue = Some(id);
                                        cx.notify();
                                    })
                                    .ok();
                                }),
                        )
                    })
                })
        });
        let text = chosen.map(queues::waiting_text);
        let muted = cx.theme().muted_foreground;
        v_flex()
            .gap_1p5()
            .child(h_flex().min_h(px(28.)).gap_3().child(choice).children(pick))
            .children(text.map(|t| note(t, muted)))
    }

    /// True when the dialog can close.
    fn submit(&mut self, cx: &mut Context<Self>) -> bool {
        let links = read_links(&self.links.read(cx).value());
        if let Some(bad) = links.invalid {
            let bad: String = bad.chars().take(60).collect();
            return self.fail(
                format!("“{bad}” isn't a web link. Links start with http:// or https://."),
                cx,
            );
        }
        if links.urls.is_empty() {
            return self.fail("Paste at least one link.", cx);
        }
        let typed = self.name.read(cx).value().trim().to_owned();
        let name = (links.urls.len() == 1 && !typed.is_empty()).then(|| clean_file_name(&typed));
        let connections = app::settings(cx).connections;
        for url in links.urls {
            let new = NewDownload {
                name: name.clone(),
                connections: Some(connections),
                queue: self.queue,
                ..NewDownload::new(url, &self.folder)
            };
            self.downloads.update(cx, |d, cx| d.add(new, cx));
        }
        true
    }
}

impl Render for AddForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let links = read_links(&self.links.read(cx).value());
        let known = (self.downloads.read(cx).rows().iter())
            .find(|d| links.urls.contains(&d.url))
            .map(display_name);
        let muted = cx.theme().muted_foreground;
        let many = links.urls.len() > 1;
        let hint = if let Some(name) = known {
            format!("“{name}” is already in your list. Adding it downloads it again.")
        } else if many {
            format!("{} links to add", links.urls.len())
        } else {
            "One link per line.".to_owned()
        };
        let change = Button::new("folder").on_click(cx.listener(|_, _, _, cx| {
            choose_folder(cx, |this: &mut Self, folder, cx| {
                this.folder = folder;
                cx.notify();
            });
        }));
        v_flex()
            .pt_2()
            .text_size(px(14.))
            .gap_4()
            .child(
                v_flex()
                    .gap_1p5()
                    .child(field(
                        "Links",
                        Textarea::new(&self.links).aria_label("Links"),
                    ))
                    .map(|f| match self.error.clone() {
                        Some(e) => f.child(error_note(e, cx)),
                        None => f.child(note(hint, muted)),
                    }),
            )
            .when(!many, |f| {
                f.child(field(
                    "File name (optional)",
                    Input::new(&self.name).aria_label("File name"),
                ))
            })
            .child(field("Save to", folder_row(&self.folder, change, cx)))
            .child(self.when(cx))
    }
}

/// `queue` is the one on screen, most likely where a new download should go.
pub fn open_add(
    downloads: Entity<Downloads>,
    queue: Option<QueueId>,
    window: &mut Window,
    cx: &mut App,
) {
    if window.has_active_dialog(cx) {
        return;
    }
    let form = cx.new(|cx| AddForm::new(downloads, queue, window, cx));
    let first = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            let links = form.read(cx).links.clone();
            links.focus_handle(cx).focus(window, cx);
        }
        let (submit, enter) = (form.clone(), form.clone());
        dialog
            .title("Add downloads")
            .w(px(DIALOG_WIDTH))
            .child(form.clone())
            .on_ok(move |_, _, cx| enter.update(cx, |f, cx| f.submit(cx)))
            .footer(buttons(Button::new("add-links").label("Add"), move |cx| {
                submit.update(cx, |f, cx| f.submit(cx))
            }))
    });
}

struct LinkForm {
    downloads: Entity<Downloads>,
    id: DownloadId,
    login: bool,
    link: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    error: Option<SharedString>,
}

impl LinkForm {
    fn submit(&mut self, cx: &mut Context<Self>) -> bool {
        let mut links = read_links(&self.link.read(cx).value());
        if links.invalid.is_some() || links.urls.len() != 1 {
            self.error = Some("Enter one link that starts with http:// or https://.".into());
            cx.notify();
            return false;
        }
        let text = |i: &Entity<InputState>| {
            let value = i.read(cx).value().to_string();
            (!value.is_empty()).then_some(value)
        };
        let details = RequestDetails {
            username: text(&self.user),
            password: text(&self.password),
            ..Default::default()
        };
        let (id, url) = (self.id, links.urls.remove(0));
        self.downloads
            .update(cx, |d, cx| d.refresh_link(id, url, details, cx));
        true
    }
}

impl Render for LinkForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let help = if self.login {
            "The site asks for a user name and password. They are used for this download only."
        } else {
            "Find the download on its site again, copy the new link and paste it here. \
             What you have so far is kept if it's the same file."
        };
        v_flex()
            .pt_2()
            .text_size(px(14.))
            .gap_4()
            .child(note(help, cx.theme().muted_foreground))
            .child(field("Link", Input::new(&self.link).aria_label("Link")))
            .when_some(self.error.clone(), |f, e| f.child(error_note(e, cx)))
            .when(self.login, |f| {
                f.child(field(
                    "User name",
                    Input::new(&self.user).aria_label("User name"),
                ))
                .child(field(
                    "Password",
                    Input::new(&self.password)
                        .aria_label("Password")
                        .mask_toggle(),
                ))
            })
    }
}

pub fn open_refresh(
    downloads: Entity<Downloads>,
    id: DownloadId,
    login: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(old) = downloads.read(cx).get(id).map(|d| d.url.to_string()) else {
        return;
    };
    // A link just copied is most likely the new one.
    let copied = clipboard(cx).filter(|c| !login && !c.contains('\n'));
    let form = cx.new(|cx| LinkForm {
        downloads,
        id,
        login,
        link: cx.new(|cx| InputState::new(window, cx).default_value(copied.unwrap_or(old))),
        user: cx.new(|cx| InputState::new(window, cx)),
        password: cx.new(|cx| InputState::new(window, cx).masked(true)),
        error: None,
    });
    let first = Cell::new(true);
    let (title, button) = if login {
        ("Enter login", "Log in and resume")
    } else {
        ("Refresh link", "Refresh link")
    };
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            let f = form.read(cx);
            let input = if login { &f.user } else { &f.link }.clone();
            input.focus_handle(cx).focus(window, cx);
        }
        let (submit, enter) = (form.clone(), form.clone());
        dialog
            .title(title)
            .w(px(DIALOG_WIDTH))
            .child(form.clone())
            .on_ok(move |_, _, cx| enter.update(cx, |f, cx| f.submit(cx)))
            .footer(buttons(Button::new("use-link").label(button), move |cx| {
                submit.update(cx, |f, cx| f.submit(cx))
            }))
    });
}
