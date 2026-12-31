//! The panel below the list: one download in full.

use super::{CloseDetails, OpenFolder, RefreshLink, Restart, Resume, Tabular, table::status_pill};
use crate::{
    downloads::{Downloads, SAMPLES},
    format,
    icons::Lucide,
    model::{Status, display_name},
    theme,
};
use gpui_kit::{
    Action, App, Bounds, Hsla, IntoElement, ParentElement as _, PathBuilder, Pixels, SharedString,
    Styled as _, Window, canvas,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    div, fill, point,
    prelude::FluentBuilder as _,
    px, size,
};
use luvea_engine::{DownloadInfo, FailureKind, Segment, State};

fn action_button(id: &'static str, label: &'static str, action: impl Action) -> Button {
    let action = action.boxed_clone();
    Button::new(id)
        .outline()
        .small()
        .label(label)
        .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
}

pub fn render(d: &DownloadInfo, downloads: &Downloads, cx: &App) -> impl IntoElement {
    let t = cx.theme();
    let status = Status::of(d);
    let active = d.state == State::Active;
    let finished = d.state == State::Finished;

    let header = h_flex()
        .gap_2()
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_semibold()
                .child(display_name(d)),
        )
        .child(status_pill(status, cx))
        .child(div().flex_1())
        .when(active, |h| {
            h.child(
                div()
                    .flex_none()
                    .text_size(px(13.))
                    .text_color(t.muted_foreground)
                    .tabular()
                    .child(format::count(d.connections, "connection", "connections")),
            )
        })
        .when(finished, |h| {
            h.child(action_button("details-folder", "Open folder", OpenFolder))
        })
        .child(
            Button::new("close-details")
                .ghost()
                .small()
                .icon(Icon::new(Lucide::X))
                .tooltip("Close details")
                .on_click(|_, window, cx| window.dispatch_action(Box::new(CloseDetails), cx)),
        );

    let amount = match d.total {
        Some(total) if !finished => {
            format!("{} of {}", format::size(d.received), format::size(total))
        }
        Some(total) => format::size(total),
        None => format::size(d.received),
    };
    let resumable = match d.resumable {
        Some(true) => "Yes",
        Some(false) => "No. Pausing starts this file again",
        None => "Not known yet",
    };
    let queue = d.queue.and_then(|id| downloads.queue(id));
    let queue = queue.map(|q| q.plan.name.clone());
    let facts = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1p5()
        .child(fact("Size", amount, cx))
        .child(fact("Folder", d.dir.display().to_string(), cx))
        .child(fact("Link", d.url.to_string(), cx))
        .when(!finished, |f| f.child(fact("Can resume", resumable, cx)))
        .when_some(queue, |f, name| f.child(fact("Queue", name, cx)))
        .when_some(d.limit.filter(|_| !finished), |f, limit| {
            f.child(fact("Limit", format::limit(limit), cx))
        });

    v_flex()
        .flex_none()
        .p_4()
        .gap_3()
        .rounded(t.radius_lg)
        .border_1()
        .border_color(t.border)
        .child(header)
        .when(!finished, |p| {
            p.child(segment_map(
                downloads.segments(d.id),
                d.total,
                t.progress_bar,
                t.muted,
            ))
        })
        .when_some(d.failure.as_ref().filter(|_| !active), |p, failure| {
            p.child(problem(failure.kind, &failure.message, status, cx))
        })
        .child(
            h_flex()
                .items_start()
                .gap_6()
                .child(facts)
                .when(active, |r| {
                    r.child(speed_graph(downloads.speeds(d.id), d.speed, cx))
                }),
        )
}

fn fact(label: &'static str, value: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    h_flex()
        .gap_2()
        .text_size(px(13.))
        .child(
            div()
                .flex_none()
                .w(px(80.))
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(div().min_w_0().truncate().tabular().child(value.into()))
}

/// What went wrong and the button that fixes it.
fn problem(kind: FailureKind, message: &str, status: Status, cx: &App) -> impl IntoElement {
    let colors = theme::pill(status, cx);
    let fix = match kind {
        FailureKind::LinkExpired | FailureKind::NotFound => {
            action_button("fix", "Refresh link", RefreshLink)
        }
        FailureKind::LoginRequired => action_button("fix", "Enter login", RefreshLink),
        FailureKind::FileChanged => action_button("fix", "Restart", Restart),
        _ => action_button("fix", "Resume", Resume),
    };
    h_flex()
        .gap_3()
        .px_3()
        .py_2()
        .rounded(cx.theme().radius)
        .bg(colors.fill)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(13.))
                .text_color(colors.text)
                .child(message.to_owned()),
        )
        .child(fix)
}

/// The file from start to end, with the parts that have arrived filled in.
fn segment_map(
    segments: Vec<Segment>,
    total: Option<u64>,
    done: Hsla,
    rest: Hsla,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |area: Bounds<Pixels>, _, window: &mut Window, _| {
            window.paint_quad(fill(area, rest).corner_radii(px(3.)));
            let Some(total) = total.filter(|t| *t > 0) else {
                return;
            };
            let width = f32::from(area.size.width);
            let x = |byte: u64| (byte as f64 / total as f64) as f32 * width;
            for s in &segments {
                let (from, to) = (x(s.start), x(s.pos));
                if to - from < 0.5 {
                    continue;
                }
                let part = Bounds::new(
                    area.origin + point(px(from), px(0.)),
                    // The gap shows where one connection's part ends.
                    size(px((to - from - 1.).max(0.5)), area.size.height),
                );
                window.paint_quad(fill(part, done).corner_radii(px(2.)));
            }
        },
    )
    .w_full()
    .h(px(14.))
}

fn speed_graph(speeds: Vec<u64>, now: u64, cx: &App) -> impl IntoElement {
    let t = cx.theme();
    let (line, base) = (t.progress_bar, t.border);
    let top = speeds.iter().copied().max().unwrap_or(0);
    let numbers = h_flex()
        .justify_between()
        .text_size(px(13.))
        .tabular()
        .child(div().font_medium().child(format::speed(now)))
        .child(
            div()
                .text_color(t.muted_foreground)
                .child(format!("Peak {}", format::speed(top))),
        );
    let paint = move |area: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
        let (w, h) = (f32::from(area.size.width), f32::from(area.size.height));
        let floor = Bounds::new(
            area.origin + point(px(0.), px(h - 1.)),
            size(area.size.width, px(1.)),
        );
        window.paint_quad(fill(floor, base));
        if speeds.len() < 2 || top == 0 {
            return;
        }
        let step = w / (SAMPLES - 1) as f32;
        // The newest sample sits at the right edge.
        let first = w - step * (speeds.len() - 1) as f32;
        let at = |ix: usize| {
            let y = h - 1. - speeds[ix] as f32 / top as f32 * (h - 4.);
            area.origin + point(px(first + step * ix as f32), px(y))
        };
        let mut shade = PathBuilder::fill();
        shade.move_to(area.origin + point(px(first), px(h - 1.)));
        let mut stroke = PathBuilder::stroke(px(1.5));
        stroke.move_to(at(0));
        for ix in 0..speeds.len() {
            shade.line_to(at(ix));
            if ix > 0 {
                stroke.line_to(at(ix));
            }
        }
        shade.line_to(area.origin + point(px(w), px(h - 1.)));
        shade.close();
        if let Ok(path) = shade.build() {
            window.paint_path(path, line.opacity(0.1));
        }
        if let Ok(path) = stroke.build() {
            window.paint_path(path, line);
        }
    };
    v_flex()
        .flex_none()
        .w(px(240.))
        .gap_1()
        .child(numbers)
        .child(canvas(|_, _, _| {}, paint).w_full().h(px(64.)))
}
