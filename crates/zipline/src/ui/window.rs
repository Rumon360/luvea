//! The main window.

use super::{
    Add, CONTEXT, CloseDetails, CopyLink, DeleteFile, Find, Open, OpenFolder, OpenSettings,
    PasteLinks, Pause, RefreshLink, Remove, Restart, Resume, SelectAll, Tabular, add, confirm,
    details, preferences,
    table::{ROW, Rows, category_icon},
};
use crate::{
    app::{self, Zipline},
    downloads::{Change, Downloads},
    format,
    icons::{LOGO, Lucide},
    model::{Category, Filter, clipboard_links},
    settings::Appearance,
    theme,
};
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, ElementId, Entity, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, Styled as _,
    Subscription, Window,
    component::{
        ActiveTheme as _, Collapsible, FocusableExt as _, Icon, Sizable as _, Size, StyledExt as _,
        TitleBar, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        notification::Notification,
        sidebar::{Sidebar, SidebarGroup, SidebarItem, SidebarMenu, SidebarMenuItem},
        table::{DataTable, TableEvent, TableState},
        v_flex,
    },
    div, img,
    prelude::FluentBuilder as _,
    px,
};
use zipline_engine::{DownloadId, DownloadInfo, FailureKind, State};

/// Below this the sidebar shows icons only.
const WIDE: f32 = 960.;

/// A sidebar group with space above, so groups read as separate.
#[derive(Clone)]
struct Section(SidebarGroup<SidebarMenu>, Pixels);

impl Collapsible for Section {
    fn is_collapsed(&self) -> bool {
        self.0.is_collapsed()
    }

    fn collapsed(self, collapsed: bool) -> Self {
        Self(self.0.collapsed(collapsed), self.1)
    }
}

impl SidebarItem for Section {
    fn render(
        self,
        id: impl Into<ElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        div().pt(self.1).child(self.0.render(id, window, cx))
    }
}

pub struct MainWindow {
    downloads: Entity<Downloads>,
    table: Entity<TableState<Rows>>,
    search: Entity<InputState>,
    /// The download in the details panel.
    shown: Option<DownloadId>,
    _subscriptions: Vec<Subscription>,
}

impl MainWindow {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let downloads = cx.global::<Zipline>().downloads.clone();
        let rows = Rows::new(downloads.clone(), cx);
        let table = cx.new(|cx| {
            TableState::new(rows, window, cx)
                .multiple(true)
                .col_selectable(false)
                .col_movable(false)
                .col_resizable(false)
        });
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search downloads"));

        let subscriptions = vec![
            cx.subscribe_in(
                &downloads,
                window,
                |this, _, change, window, cx| match change {
                    Change::List => this.rebuild(cx),
                    Change::Progress => {
                        this.table.update(cx, |_, cx| cx.notify());
                        cx.notify();
                    }
                    Change::Ended(_) => {}
                    Change::Error(text) => window
                        .push_notification(Notification::error(text.clone()).autohide(false), cx),
                },
            ),
            cx.subscribe_in(&table, window, Self::on_table),
            cx.subscribe(&search, |this, search, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = search.read(cx).value().to_string();
                    this.table.update(cx, |t, _| t.delegate_mut().search = text);
                    this.rebuild(cx);
                }
            }),
            cx.observe_window_bounds(window, |this, window, cx| this.fit(window, cx)),
            cx.observe_window_appearance(window, |_, _, cx| {
                if app::settings(cx).appearance == Appearance::System {
                    theme::apply(Appearance::System, cx);
                }
            }),
        ];
        table.focus_handle(cx).focus(window, cx);
        let mut this = Self {
            downloads,
            table,
            search,
            shown: None,
            _subscriptions: subscriptions,
        };
        this.fit(window, cx);
        this
    }

    /// Leaves out the least useful column when there is no room for it.
    fn fit(&mut self, window: &Window, cx: &mut Context<Self>) {
        let narrow = window.viewport_size().width < px(WIDE);
        self.table.update(cx, |t, cx| {
            if t.delegate().narrow != narrow {
                t.delegate_mut().narrow = narrow;
                t.refresh(cx);
            }
        });
    }

    fn on_table(
        &mut self,
        table: &Entity<TableState<Rows>>,
        event: &TableEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TableEvent::SelectRow(row) => {
                self.shown = table.read(cx).delegate().row(*row, cx).map(|d| d.id);
                cx.notify();
            }
            TableEvent::DoubleClickedRow(_) => self.open(&Open, window, cx),
            // The menu acts on the selection, so that has to include the row
            // under the pointer.
            TableEvent::RightClickedRow(Some(row)) => {
                let row = *row;
                table.update(cx, |t, cx| {
                    if !t.is_row_selected(row, cx) {
                        t.set_selected_row(row, cx);
                    }
                });
            }
            _ => {}
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |t, cx| {
            t.delegate_mut().rebuild(cx);
            t.refresh(cx);
        });
        if let Some(id) = self.shown
            && self.table.read(cx).delegate().position(id, cx).is_none()
        {
            self.shown = None;
        }
        cx.notify();
    }

    fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.table
            .update(cx, |t, _| t.delegate_mut().filter = filter);
        self.rebuild(cx);
    }

    fn selected(&self, cx: &App) -> Vec<DownloadInfo> {
        let table = self.table.read(cx);
        (table.selected_rows(cx).into_iter())
            .filter_map(|row| table.delegate().row(row, cx).cloned())
            .collect()
    }

    fn selected_in(&self, states: &[State], cx: &App) -> Vec<DownloadId> {
        (self.selected(cx).iter())
            .filter(|d| states.contains(&d.state))
            .map(|d| d.id)
            .collect()
    }

    fn add(&mut self, _: &Add, window: &mut Window, cx: &mut Context<Self>) {
        add::open_add(self.downloads.clone(), window, cx);
    }

    /// Opens the Add dialog, which reads the clipboard itself.
    fn paste(&mut self, _: &PasteLinks, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|c| c.text());
        if text.is_some_and(|t| clipboard_links(&t).is_some()) {
            add::open_add(self.downloads.clone(), window, cx);
        } else {
            window.push_notification(
                Notification::info(
                    "Copy a link that starts with http:// or https://, then paste again.",
                )
                .title("No link on the clipboard"),
                cx,
            );
        }
    }

    fn resume(&mut self, _: &Resume, _: &mut Window, cx: &mut Context<Self>) {
        let ids = self.selected_in(&[State::Paused, State::Failed], cx);
        self.downloads.update(cx, |d, cx| d.resume(ids, cx));
    }

    fn pause(&mut self, _: &Pause, _: &mut Window, cx: &mut Context<Self>) {
        let ids = self.selected_in(&[State::Active], cx);
        self.downloads.update(cx, |d, cx| d.pause(ids, cx));
    }

    fn restart(&mut self, _: &Restart, _: &mut Window, cx: &mut Context<Self>) {
        for d in self.selected(cx) {
            self.downloads.update(cx, |all, cx| all.restart(d.id, cx));
        }
    }

    fn open(&mut self, _: &Open, window: &mut Window, cx: &mut Context<Self>) {
        for d in self.selected(cx) {
            let Some(name) = d.name.filter(|_| d.state == State::Finished) else {
                continue;
            };
            let file = d.dir.join(name);
            if file.exists() {
                cx.open_with_system(&file);
            } else {
                missing(window, cx);
            }
        }
    }

    fn open_folder(&mut self, _: &OpenFolder, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.selected(cx).into_iter().next() else {
            return;
        };
        let file = d.name.map(|n| d.dir.join(n)).filter(|f| f.exists());
        match file {
            Some(file) => cx.reveal_path(&file),
            None if d.dir.exists() => cx.open_with_system(&d.dir),
            None => missing(window, cx),
        }
    }

    fn copy_link(&mut self, _: &CopyLink, _: &mut Window, cx: &mut Context<Self>) {
        let links: Vec<String> = (self.selected(cx).iter())
            .map(|d| d.url.to_string())
            .collect();
        if !links.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(links.join("\n")));
        }
    }

    fn refresh_link(&mut self, _: &RefreshLink, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.selected(cx);
        let Some(d) = chosen.iter().find(|d| d.state != State::Finished) else {
            return;
        };
        let login = (d.failure.as_ref()).is_some_and(|f| f.kind == FailureKind::LoginRequired);
        add::open_refresh(self.downloads.clone(), d.id, login, window, cx);
    }

    fn remove(&mut self, _: &Remove, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.selected(cx);
        if !chosen.is_empty() {
            confirm::remove(self.downloads.clone(), chosen, window, cx);
        }
    }

    fn delete_file(&mut self, _: &DeleteFile, window: &mut Window, cx: &mut Context<Self>) {
        confirm::delete_files(self.downloads.clone(), self.selected(cx), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.table.update(cx, |t, cx| {
            let all = 0..t.delegate().len();
            t.set_selected_rows(all, cx);
        });
        cx.notify();
    }

    fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.search.focus_handle(cx).focus(window, cx);
    }

    fn settings(&mut self, _: &OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        preferences::open(window, cx);
    }

    fn close_details(&mut self, _: &CloseDetails, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = None;
        self.table.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn sidebar(
        &self,
        collapsed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let views = [
            (Filter::All, "All", Lucide::List),
            (Filter::Active, "Active", Lucide::Download),
            (Filter::Paused, "Paused", Lucide::CirclePause),
            (Filter::Finished, "Finished", Lucide::CircleCheck),
            (Filter::Failed, "Failed", Lucide::CircleAlert),
        ];
        let types = Category::ALL.map(|c| (Filter::Category(c), c.label(), category_icon(c)));
        let current = self.table.read(cx).delegate().filter;
        let muted = cx.theme().muted_foreground;
        let mut item = |(filter, label, icon): (Filter, &'static str, Lucide)| {
            let rows = self.downloads.read(cx).rows();
            let n = rows.iter().filter(|d| filter.matches(d)).count();
            SidebarMenuItem::new(label)
                .icon(Icon::new(icon))
                .active(filter == current)
                .accessibility_label(format!("{label}, {n}"))
                .when(n > 0, |i| {
                    i.suffix(move |_, _| {
                        div()
                            .text_size(px(13.))
                            .text_color(muted)
                            .tabular()
                            .child(n.to_string())
                    })
                })
                .on_click(cx.listener(move |this, _, _, cx| this.set_filter(filter, cx)))
        };
        let views = views.map(&mut item);
        let types = types.map(&mut item);
        let settings = SidebarMenuItem::new("Settings")
            .icon(Icon::new(Lucide::Settings))
            .on_click(cx.listener(|this, _, w, cx| this.settings(&OpenSettings, w, cx)));
        let footer = SidebarItem::render(
            SidebarMenu::new().child(settings).collapsed(collapsed),
            "sidebar-footer",
            window,
            cx,
        )
        .into_any_element();
        Sidebar::new("sidebar")
            .collapsed(collapsed)
            .when(!collapsed, |s| s.w(px(200.)))
            .child(Section(
                SidebarGroup::new("Downloads").child(SidebarMenu::new().children(views)),
                px(0.),
            ))
            .child(Section(
                SidebarGroup::new("Types").child(SidebarMenu::new().children(types)),
                px(12.),
            ))
            .footer(div().w_full().child(footer))
    }

    /// Search on the left, actions on the right. Actions for the selection
    /// appear only while they apply, so nothing here is ever greyed out.
    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let chosen = self.selected(cx);
        let any = |states: &[State]| chosen.iter().any(|d| states.contains(&d.state));
        let muted = cx.theme().muted_foreground;
        let tool = |id: &'static str, icon: Lucide, label: &'static str| {
            Button::new(id)
                .outline()
                .icon(Icon::new(icon).text_color(muted))
                .label(label)
        };
        let search = Input::new(&self.search)
            .cleanable(true)
            .aria_label("Search downloads")
            .prefix(Icon::new(Lucide::Search).small().text_color(muted));
        h_flex()
            .flex_none()
            .gap_2()
            .child(div().flex_1().min_w(px(120.)).max_w(px(280.)).child(search))
            .child(div().flex_1())
            .when(chosen.len() > 1, |t| {
                t.child(
                    div()
                        .flex_none()
                        .pr_2()
                        .text_size(px(13.))
                        .text_color(muted)
                        .child(format!("{} selected", chosen.len())),
                )
            })
            .when(any(&[State::Paused, State::Failed]), |t| {
                t.child(
                    tool("resume", Lucide::Play, "Resume")
                        .on_click(cx.listener(|this, _, w, cx| this.resume(&Resume, w, cx))),
                )
            })
            .when(any(&[State::Active]), |t| {
                t.child(
                    tool("pause", Lucide::Pause, "Pause")
                        .on_click(cx.listener(|this, _, w, cx| this.pause(&Pause, w, cx))),
                )
            })
            .when(!chosen.is_empty(), |t| {
                t.child(
                    tool("remove", Lucide::X, "Remove")
                        .on_click(cx.listener(|this, _, w, cx| this.remove(&Remove, w, cx))),
                )
            })
            .child(
                Button::new("add")
                    .primary()
                    .icon(Icon::new(Lucide::Plus))
                    .label("Add")
                    .on_click(cx.listener(|this, _, w, cx| this.add(&Add, w, cx))),
            )
    }

    fn status(&self, cx: &App) -> impl IntoElement + use<> {
        let rows = self.downloads.read(cx).rows();
        let active: Vec<_> = rows.iter().filter(|d| d.state == State::Active).collect();
        let speed: u64 = active.iter().map(|d| d.speed).sum();
        let t = cx.theme();
        h_flex()
            .flex_none()
            .h(px(28.))
            .px_4()
            .gap_4()
            .border_t_1()
            .border_color(t.border)
            .bg(t.status_bar)
            .text_size(px(13.))
            .text_color(t.muted_foreground)
            .tabular()
            .map(|b| {
                if active.is_empty() {
                    b.child(format::count(rows.len(), "download", "downloads"))
                } else {
                    b.child(format!("{} active", active.len()))
                        .child(format!("{} total", format::speed(speed)))
                }
            })
    }

    fn title_bar(&self) -> impl IntoElement + use<> {
        TitleBar::new().h(px(40.)).child(
            h_flex()
                .gap_2()
                .child(img(LOGO).size(px(20.)))
                .child(div().font_medium().child("Zipline")),
        )
    }
}

fn missing(window: &mut Window, cx: &mut App) {
    window.push_notification(
        Notification::warning("It was moved, renamed or deleted. You can download it again.")
            .title("The file isn't there")
            .autohide(false),
        cx,
    );
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = window.viewport_size().width < px(WIDE);
        let shown = (self.shown).and_then(|id| self.downloads.read(cx).get(id).cloned());
        let keyboard =
            self.table.focus_handle(cx).is_focused(window) && window.last_input_was_keyboard();
        let table = DataTable::new(&self.table)
            .with_size(Size::Size(px(ROW)))
            .header_row_height(px(40.))
            .bordered(false)
            .focus_ring(false)
            .accessibility_label("Downloads");
        let main = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .p_4()
            .gap_4()
            .child(self.toolbar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .rounded(cx.theme().radius_lg)
                    .border_1()
                    // Shows where the keyboard is before a row is chosen.
                    .border_color(if keyboard {
                        cx.theme().ring
                    } else {
                        cx.theme().border
                    })
                    .child(table),
            )
            .when_some(shown, |v, d| {
                v.child(details::render(&d, self.downloads.read(cx), cx))
            });
        v_flex()
            .key_context(CONTEXT)
            .size_full()
            .on_action(cx.listener(Self::add))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::resume))
            .on_action(cx.listener(Self::pause))
            .on_action(cx.listener(Self::restart))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::open_folder))
            .on_action(cx.listener(Self::copy_link))
            .on_action(cx.listener(Self::refresh_link))
            .on_action(cx.listener(Self::remove))
            .on_action(cx.listener(Self::delete_file))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(Self::settings))
            .on_action(cx.listener(Self::close_details))
            .child(self.title_bar())
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(self.sidebar(narrow, window, cx))
                    .child(main),
            )
            .child(self.status(cx))
    }
}
