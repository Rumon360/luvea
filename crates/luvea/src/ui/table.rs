//! The download list.

use super::{
    CopyLink, DeleteFile, Open, OpenFolder, Pause, RefreshLink, Remove, Restart, Resume, Tabular,
    limits, queues,
};
use crate::{
    downloads::Downloads,
    format,
    icons::Lucide,
    model::{self, Category, Filter, Sort, SortBy, Status, display_name},
    theme,
};
use gpui_kit::{
    AnyElement, App, Context, Div, Edges, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window,
    base::SelectionKey,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex,
        menu::{PopupMenu, PopupMenuItem},
        progress::Progress,
        table::{Column, ColumnSort, TableDelegate, TableState},
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use luvea_engine::{DownloadId, DownloadInfo, State};
use std::{
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

pub const ROW: f32 = 44.;

/// Name and progress share the width that is left, so neither one takes over.
const COLUMNS: [(SortBy, &str, &str, f32); 6] = [
    (SortBy::Name, "name", "Name", 150.),
    (SortBy::Progress, "progress", "Status", 150.),
    (SortBy::Size, "size", "Size", 84.),
    (SortBy::Speed, "speed", "Speed", 96.),
    (SortBy::Left, "left", "Time left", 104.),
    // Left out of narrow windows, so it stays last.
    (SortBy::Added, "added", "Added", 104.),
];

pub struct Rows {
    pub downloads: Entity<Downloads>,
    pub filter: Filter,
    pub search: String,
    pub narrow: bool,
    sort: Sort,
    visible: Vec<usize>,
}

impl Rows {
    pub fn new(downloads: Entity<Downloads>, cx: &App) -> Self {
        let mut this = Self {
            downloads,
            filter: Filter::All,
            search: String::new(),
            narrow: false,
            sort: Sort::default(),
            visible: Vec::new(),
        };
        this.rebuild(cx);
        this
    }

    pub fn rebuild(&mut self, cx: &App) {
        let rows = self.downloads.read(cx).rows();
        self.visible = model::visible(rows, self.filter, &self.search, self.sort);
    }

    pub fn row<'a>(&self, row: usize, cx: &'a App) -> Option<&'a DownloadInfo> {
        self.downloads.read(cx).rows().get(*self.visible.get(row)?)
    }

    pub fn position(&self, id: DownloadId, cx: &App) -> Option<usize> {
        let rows = self.downloads.read(cx).rows();
        (self.visible.iter()).position(|ix| rows.get(*ix).is_some_and(|d| d.id == id))
    }

    pub fn len(&self) -> usize {
        self.visible.len()
    }
}

pub fn category_icon(c: Category) -> Lucide {
    match c {
        Category::Compressed => Lucide::Archive,
        Category::Documents => Lucide::FileText,
        Category::Music => Lucide::Music,
        Category::Programs => Lucide::AppWindow,
        Category::Video => Lucide::Clapperboard,
        Category::Other => Lucide::File,
    }
}

pub fn status_pill(status: Status, cx: &App) -> impl IntoElement {
    let colors = theme::pill(status, cx);
    let icon = match status {
        Status::Connecting => Lucide::LoaderCircle,
        Status::Downloading => Lucide::Download,
        Status::Queued => Lucide::Clock,
        Status::Paused => Lucide::CirclePause,
        Status::Finished => Lucide::CircleCheck,
        Status::Attention(_) => Lucide::TriangleAlert,
        Status::Failed(_) => Lucide::CircleX,
    };
    h_flex()
        .flex_none()
        .h(px(22.))
        .gap_1()
        .pl(px(6.))
        .pr_2()
        .rounded_full()
        .bg(colors.fill)
        .text_color(colors.text)
        .text_size(px(12.))
        .font_medium()
        .child(Icon::new(icon).size(px(14.)))
        .child(status.label())
}

fn now() -> u64 {
    (SystemTime::now().duration_since(UNIX_EPOCH)).map_or(0, |t| t.as_secs())
}

fn progress_text(d: &DownloadInfo) -> String {
    match d.total {
        Some(total) => format!("{}%", format::percent(d.received, total)),
        None => format::size(d.received),
    }
}

fn cell_text(d: &DownloadInfo, col: usize) -> Option<String> {
    Some(match COLUMNS[col].0 {
        SortBy::Name => display_name(d),
        SortBy::Size => format::size(d.total?),
        SortBy::Progress => match Status::of(d) {
            Status::Finished => "Finished".into(),
            Status::Downloading => progress_text(d),
            s => format!("{}, {}", s.label(), progress_text(d)),
        },
        SortBy::Speed if d.state == State::Active && d.connections > 0 => format::speed(d.speed),
        SortBy::Added => format::ago(d.added, now()),
        SortBy::Left => format::duration(model::seconds_left(d)?),
        _ => return None,
    })
}

impl TableDelegate for Rows {
    fn columns_count(&self, _: &App) -> usize {
        COLUMNS.len() - usize::from(self.narrow)
    }

    fn rows_count(&self, _: &App) -> usize {
        self.visible.len()
    }

    fn column(&self, ix: usize, _: &App) -> Column {
        let (by, key, name, width) = COLUMNS[ix];
        let sort = match self.sort {
            s if s.by != by || model::in_queue_order(self.filter, s) => ColumnSort::Default,
            s if s.descending => ColumnSort::Descending,
            _ => ColumnSort::Ascending,
        };
        let column = Column::new(key, name)
            .width(px(width))
            .min_width(px(width))
            .movable(false)
            .paddings(Edges {
                left: px(12.),
                right: px(12.),
                ..Default::default()
            })
            .sort(sort);
        match by {
            SortBy::Name | SortBy::Progress => column,
            _ => column.text_right(),
        }
    }

    fn fill_column(&self, ix: usize, _: &App) -> bool {
        ix <= 1
    }

    fn perform_sort(
        &mut self,
        ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.sort = match sort {
            ColumnSort::Default => Sort::default(),
            _ => Sort {
                by: COLUMNS[ix].0,
                descending: matches!(sort, ColumnSort::Descending),
            },
        };
        self.rebuild(cx);
        cx.notify();
    }

    fn render_th(
        &mut self,
        ix: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .w_full()
            .text_size(px(13.))
            .font_medium()
            .child(COLUMNS[ix].2)
    }

    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        div().id(("row", row))
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(d) = self.row(row, cx) else {
            return div().into_any_element();
        };
        let content = match COLUMNS[col].0 {
            SortBy::Name => name_cell(d, window, cx),
            SortBy::Progress => progress_cell(d, cx),
            _ => div()
                .w_full()
                .text_right()
                .tabular()
                .text_color(cx.theme().muted_foreground)
                .children(cell_text(d, col))
                .into_any_element(),
        };
        h_flex()
            // One less for the line between rows.
            .h(px(ROW - 1.))
            .w_full()
            .text_size(px(14.))
            .child(content)
            .into_any_element()
    }

    fn cell_label(&self, row: usize, col: usize, cx: &App) -> Option<SharedString> {
        cell_text(self.row(row, cx)?, col).map(Into::into)
    }

    /// Keeps the selection on the same downloads while rows move.
    fn row_key(&self, row: usize, cx: &App) -> Option<SelectionKey> {
        self.row(row, cx).map(|d| (d.id.0 as u64).into())
    }

    fn context_menu(
        &mut self,
        row: usize,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let Some(d) = self.row(row, cx) else {
            return menu;
        };
        let finished = d.state == State::Finished;
        let active = d.state == State::Active;
        let resume = if d.state == State::Queued {
            "Start now"
        } else {
            "Resume"
        };
        let (queue, limit) = (d.queue, d.limit);
        let again = if finished {
            "Download again"
        } else {
            "Restart"
        };
        let table = cx.entity();
        // Read when an item is chosen: by then the row clicked is selected.
        let chosen: queues::Chosen = Rc::new(move |cx| {
            let table = table.read(cx);
            (table.selected_rows(cx).into_iter())
                .filter_map(|row| Some(table.delegate().row(row, cx)?.id))
                .collect()
        });
        let downloads = self.downloads.clone();
        let choose: limits::Choose = Rc::new({
            let (downloads, chosen) = (downloads.clone(), chosen.clone());
            move |limit, cx| {
                let ids = chosen(cx);
                downloads.update(cx, |d, cx| d.limit(&ids, limit, cx));
            }
        });
        let to_queue = PopupMenu::build(window, cx, move |menu, _, cx| {
            queues::menu(menu, &downloads, &chosen, queue, cx)
        });
        let slower = PopupMenu::build(window, cx, move |menu, _, _| {
            limits::menu(menu, limit, &choose)
        });
        let to_queue = PopupMenuItem::submenu("Move to queue", to_queue);
        let slower = PopupMenuItem::submenu("Limit speed", slower);
        menu.min_w(px(200.))
            .menu_with_disabled("Open", Box::new(Open), !finished)
            .menu("Open folder", Box::new(OpenFolder))
            .separator()
            .when(!finished && !active, |m| m.menu(resume, Box::new(Resume)))
            .when(active, |m| m.menu("Pause", Box::new(Pause)))
            .menu(again, Box::new(Restart))
            .when(!finished, |m| m.separator().item(to_queue).item(slower))
            .separator()
            .menu("Copy link", Box::new(CopyLink))
            .when(!finished, |m| {
                m.menu("Refresh link…", Box::new(RefreshLink))
            })
            .separator()
            .menu("Remove from list", Box::new(Remove))
            .menu_with_disabled("Delete file…", Box::new(DeleteFile), !finished)
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let search = self.search.trim();
        let (icon, title, text) = if self.downloads.read(cx).rows().is_empty() {
            (
                Lucide::Download,
                "No downloads yet".to_owned(),
                "Copy a link, then select Add or press Ctrl+V.",
            )
        } else if search.is_empty() && matches!(self.filter, Filter::Queue(_)) {
            (
                Lucide::ListOrdered,
                "This queue is empty".to_owned(),
                "Right-click a download and choose Move to queue, or pick it when you add one.",
            )
        } else if !search.is_empty() {
            (
                Lucide::Search,
                format!("Nothing matches “{search}”"),
                "Try fewer words, or part of the file name or link.",
            )
        } else {
            (
                Lucide::Inbox,
                "Nothing here".to_owned(),
                "Downloads show up here when they match this view.",
            )
        };
        let muted = cx.theme().muted_foreground;
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_1()
            .child(Icon::new(icon).size(px(28.)).mb_2().text_color(muted))
            .child(div().font_medium().child(title))
            .child(div().text_size(px(13.)).text_color(muted).child(text))
    }
}

fn name_cell(d: &DownloadInfo, window: &Window, cx: &App) -> AnyElement {
    let name: SharedString = display_name(d).into();
    let tip = name.clone();
    // Only names that may be cut short need one. This guesses the room left
    // by the sidebar and the other columns, and errs towards showing it.
    let room = (f32::from(window.viewport_size().width) - 720.) / 2.;
    let long = name.chars().count() as f32 * 7. > room;
    h_flex()
        .id(("name", d.id.0 as usize))
        .w_full()
        .min_w_0()
        .gap_2()
        .child(
            Icon::new(category_icon(Category::of(&name)))
                .small()
                .flex_none()
                .text_color(cx.theme().muted_foreground),
        )
        .child(div().min_w_0().truncate().child(name))
        .when(long, |n| {
            n.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        })
        .into_any_element()
}

fn progress_cell(d: &DownloadInfo, cx: &App) -> AnyElement {
    let status = Status::of(d);
    let text = div()
        .flex_none()
        .tabular()
        .text_size(px(13.))
        .text_color(cx.theme().muted_foreground);
    let row = h_flex().w_full().gap_2();
    match status {
        Status::Downloading => {
            let bar = Progress::new(("bar", d.id.0 as usize)).flex_1().h(px(6.));
            let bar = match d.total {
                Some(total) => bar.value((d.received as f64 / total.max(1) as f64 * 100.) as f32),
                None => bar.loading(true),
            };
            row.child(bar)
                .child(text.min_w(px(34.)).text_right().child(progress_text(d)))
        }
        Status::Finished => row.child(status_pill(status, cx)),
        _ => row
            .child(status_pill(status, cx))
            .when(d.received > 0, |r| r.child(text.child(progress_text(d)))),
    }
    .into_any_element()
}
