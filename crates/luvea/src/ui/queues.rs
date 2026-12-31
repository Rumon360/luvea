//! The bar above a queue, its settings and the countdown after it.

use super::{
    add::{DIALOG_WIDTH, buttons, error_note, field, note},
    confirm,
};
use crate::{
    app::Luvea,
    downloads::Downloads,
    icons::Lucide,
    model::{self, DAYS},
    platform,
    power::{self, Power},
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        dialog::DialogId,
        h_flex,
        input::{Input, InputState},
        menu::{PopupMenu, PopupMenuItem},
        radio::{Radio, RadioGroup},
        switch::Switch,
        time_field::{HourCycle, TimeField, TimeFieldState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use jiff::civil::Time;
use luvea_engine::{DownloadId, MAIN, Plan, Queue, QueueId, Schedule, Then};
use std::{cell::Cell, rc::Rc};

/// Above the list while it shows a queue. `chosen` are its selected rows.
pub fn bar(
    q: &Queue,
    empty: bool,
    chosen: Vec<DownloadId>,
    downloads: &Entity<Downloads>,
    cx: &App,
) -> impl IntoElement + use<> {
    let (id, running) = (q.id, q.running);
    let muted = cx.theme().muted_foreground;
    let shift = |name: &'static str, icon, label: &'static str, up| {
        let (downloads, chosen) = (downloads.clone(), chosen.clone());
        Button::new(name)
            .ghost()
            .small()
            .icon(Icon::new(icon).text_color(muted))
            .tooltip(label)
            .accessibility_label(label)
            .on_click(move |_, _, cx| {
                downloads.update(cx, |d, cx| d.shift(id, &chosen, up, cx));
            })
    };
    let (icon, label) = if running {
        (Lucide::Square, "Stop queue")
    } else {
        (Lucide::Play, "Start queue")
    };
    let (run, edit) = (downloads.clone(), downloads.clone());
    h_flex()
        .flex_none()
        .gap_2()
        .pl_4()
        .pr_2()
        .py_2()
        .rounded(cx.theme().radius_lg)
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex_none()
                .max_w(px(200.))
                .truncate()
                .font_semibold()
                .child(q.plan.name.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.))
                .text_color(muted)
                .child(model::queue_text(q, platform::uses_24_hours())),
        )
        .when(!chosen.is_empty(), |b| {
            b.child(shift("queue-up", Lucide::ArrowUp, "Move up", true))
                .child(shift("queue-down", Lucide::ArrowDown, "Move down", false))
        })
        .child(
            Button::new("queue-settings")
                .ghost()
                .small()
                .icon(Icon::new(Lucide::Settings2).text_color(muted))
                .tooltip("Queue settings")
                .accessibility_label("Queue settings")
                .on_click(move |_, window, cx| {
                    open(edit.clone(), Some(id), Vec::new(), window, cx);
                }),
        )
        .when(running || !empty, |b| {
            b.child(
                Button::new("queue-run")
                    .outline()
                    .small()
                    .icon(Icon::new(icon).text_color(muted))
                    .label(label)
                    .on_click(move |_, _, cx| {
                        run.update(cx, |d, cx| d.run_queue(id, !running, cx));
                    }),
            )
        })
}

/// Tells which downloads a menu is about.
pub type Chosen = Rc<dyn Fn(&App) -> Vec<DownloadId>>;

/// "Move to queue" for downloads that are in `current`.
pub fn menu(
    menu: PopupMenu,
    downloads: &Entity<Downloads>,
    chosen: &Chosen,
    current: Option<QueueId>,
    cx: &App,
) -> PopupMenu {
    let to = |label: SharedString, to: Option<QueueId>| {
        let (downloads, chosen) = (downloads.clone(), chosen.clone());
        PopupMenuItem::new(label)
            .checked(to.is_some() && to == current)
            .on_click(move |_, _, cx| {
                let ids = chosen(cx);
                downloads.update(cx, |d, cx| d.enqueue(ids, to, cx));
            })
    };
    let (new, moved) = (downloads.clone(), chosen.clone());
    (downloads.read(cx).queues().iter())
        .fold(menu, |m, q| {
            m.item(to(q.plan.name.clone().into(), Some(q.id)))
        })
        .separator()
        .when(current.is_some(), |m| {
            m.item(to("Remove from queue".into(), None))
        })
        .item(
            PopupMenuItem::new("New queue…").on_click(move |_, window, cx| {
                open(new.clone(), None, moved(cx), window, cx);
            }),
        )
}

const PARALLEL: [u8; 5] = [1, 2, 3, 5, 10];
const THEN: [(Then, &str); 3] = [
    (Then::Nothing, "Do nothing"),
    (Then::Sleep, "Sleep"),
    (Then::ShutDown, "Shut down"),
];

struct Form {
    downloads: Entity<Downloads>,
    id: Option<QueueId>,
    /// Go into a new queue once it exists.
    moved: Vec<DownloadId>,
    name: Entity<InputState>,
    parallel: u8,
    scheduled: bool,
    start: Entity<TimeFieldState>,
    stops: bool,
    stop: Entity<TimeFieldState>,
    days: [bool; 7],
    then: Then,
    /// Offered only while Luvea doesn't start with Windows.
    with_windows: Option<bool>,
    error: Option<SharedString>,
}

fn time_field(minutes: u32, window: &mut Window, cx: &mut App) -> Entity<TimeFieldState> {
    let cycle = if platform::uses_24_hours() {
        HourCycle::H23
    } else {
        HourCycle::H12
    };
    let time = Time::constant((minutes / 60) as i8, (minutes % 60) as i8, 0, 0);
    cx.new(|cx| {
        let mut state = TimeFieldState::new(window, cx).hour_cycle(cycle);
        state.set_time(time, window, cx);
        state
    })
}

impl Form {
    fn new(
        downloads: Entity<Downloads>,
        id: Option<QueueId>,
        moved: Vec<DownloadId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let plan = id.and_then(|id| downloads.read(cx).queue(id).map(|q| q.plan.clone()));
        let plan = plan.unwrap_or_else(|| Plan::new(""));
        let s = plan.schedule.unwrap_or(Schedule {
            start: 60,
            stop: None,
            days: [true; 7],
        });
        Self {
            downloads,
            id,
            moved,
            name: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Night downloads")
                    .default_value(plan.name)
            }),
            parallel: plan.parallel,
            scheduled: plan.schedule.is_some(),
            start: time_field(s.start, window, cx),
            stops: s.stop.is_some(),
            stop: time_field(s.stop.unwrap_or(7 * 60), window, cx),
            days: s.days,
            then: plan.then,
            with_windows: (!platform::starts_with_windows()).then_some(false),
            error: None,
        }
    }

    fn fail(&mut self, text: &'static str, cx: &mut Context<Self>) -> bool {
        self.error = Some(text.into());
        cx.notify();
        false
    }

    fn submit(&mut self, cx: &mut Context<Self>) -> bool {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return self.fail("Give the queue a name.", cx);
        }
        let taken = (self.downloads.read(cx).queues().iter())
            .any(|q| Some(q.id) != self.id && q.plan.name.to_lowercase() == name.to_lowercase());
        if taken {
            return self.fail("Another queue has this name.", cx);
        }
        let minutes = |field: &Entity<TimeFieldState>| {
            let t = field.read(cx).time();
            t.hour() as u32 * 60 + t.minute() as u32
        };
        let schedule = Schedule {
            start: minutes(&self.start),
            stop: self.stops.then(|| minutes(&self.stop)),
            days: self.days,
        };
        if self.scheduled {
            if self.days == [false; 7] {
                return self.fail("Choose at least one day.", cx);
            }
            if schedule.stop == Some(schedule.start) {
                return self.fail("The start and stop times are the same.", cx);
            }
            if self.with_windows == Some(true) && platform::set_start_with_windows(true).is_err() {
                self.with_windows = Some(false);
                return self.fail("Windows didn't allow Luvea to start with it.", cx);
            }
        }
        let plan = Plan {
            name,
            parallel: self.parallel,
            schedule: self.scheduled.then_some(schedule),
            then: self.then,
        };
        let (id, moved) = (self.id, std::mem::take(&mut self.moved));
        self.downloads.update(cx, |d, cx| match id {
            Some(id) => d.change_queue(id, plan, cx),
            None => {
                if let Some(id) = d.add_queue(plan, cx) {
                    d.enqueue(moved, Some(id), cx);
                }
            }
        });
        true
    }

    fn schedule(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let days = h_flex().gap_1().children((0..7).map(|ix| {
            let on = self.days[ix];
            Button::new(DAYS[ix])
                .small()
                .label(DAYS[ix])
                .toggled(on)
                .map(|b| if on { b.primary() } else { b.outline() })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.days[ix] = !this.days[ix];
                    this.error = None;
                    cx.notify();
                }))
        }));
        let times = h_flex()
            .gap_3()
            .child("Start at")
            .child(TimeField::new(&self.start))
            .child(
                Checkbox::new("stops")
                    .label("Stop at")
                    .checked(self.stops)
                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                        this.stops = *on;
                        cx.notify();
                    })),
            )
            .child(TimeField::new(&self.stop).disabled(!self.stops));
        v_flex()
            .gap_3()
            .child(times)
            .child(days)
            .child(match self.with_windows {
                Some(on) => Checkbox::new("with-windows")
                    .label("Start Luvea with Windows, so it's open at that time")
                    .checked(on)
                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                        this.with_windows = Some(*on);
                        cx.notify();
                    }))
                    .into_any_element(),
                None => note(
                    "The PC has to be on. Luvea can stay by the clock.",
                    cx.theme().muted_foreground,
                )
                .into_any_element(),
            })
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut choices: Vec<u8> = PARALLEL.to_vec();
        if !choices.contains(&self.parallel) {
            choices.push(self.parallel);
            choices.sort_unstable();
        }
        let parallel = RadioGroup::horizontal("parallel")
            .gap_6()
            .selected_index(choices.iter().position(|n| *n == self.parallel))
            .children(
                (choices.iter())
                    .map(|n| Radio::new(("parallel", *n as usize)).label(n.to_string())),
            )
            .on_change(cx.listener(move |this, ix: &usize, _, cx| {
                this.parallel = choices[*ix];
                cx.notify();
            }));
        let then = RadioGroup::horizontal("then")
            .gap_6()
            .selected_index(THEN.iter().position(|(t, _)| *t == self.then))
            .children(THEN.map(|(_, label)| Radio::new(label).label(label)))
            .on_change(cx.listener(|this, ix: &usize, _, cx| {
                this.then = THEN[*ix].0;
                cx.notify();
            }));
        let scheduled = h_flex()
            .justify_between()
            .child(div().font_medium().child("Run on a schedule"))
            .child(
                Switch::new("scheduled")
                    .checked(self.scheduled)
                    .accessibility_label("Run on a schedule")
                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                        this.scheduled = *on;
                        this.error = None;
                        cx.notify();
                    })),
            );
        v_flex()
            .pt_2()
            .text_size(px(14.))
            .gap_5()
            .child(field("Name", Input::new(&self.name).aria_label("Name")))
            .child(field("Downloads at once", parallel))
            .child(
                v_flex()
                    .gap_3()
                    .child(scheduled)
                    .when(self.scheduled, |v| v.child(self.schedule(cx))),
            )
            .child(field("When the queue is finished", then))
            .when_some(self.error.clone(), |f, e| f.child(error_note(e, cx)))
    }
}

/// Settings of a queue, or of a new one that takes `moved` along.
pub fn open(
    downloads: Entity<Downloads>,
    id: Option<QueueId>,
    moved: Vec<DownloadId>,
    window: &mut Window,
    cx: &mut App,
) {
    if window.has_active_dialog(cx) {
        return;
    }
    let form = cx.new(|cx| Form::new(downloads.clone(), id, moved, window, cx));
    let first = Cell::new(id.is_none());
    let (title, button) = match id {
        Some(_) => ("Queue settings", "Save"),
        None => ("New queue", "Create queue"),
    };
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            let name = form.read(cx).name.clone();
            name.focus_handle(cx).focus(window, cx);
        }
        let (submit, enter) = (form.clone(), form.clone());
        let delete = id.filter(|id| *id != MAIN).map(|id| {
            let downloads = downloads.clone();
            Button::new("delete-queue")
                .ghost()
                .label("Delete queue")
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    confirm::delete_queue(downloads.clone(), id, window, cx);
                })
        });
        dialog
            .title(title)
            .w(px(DIALOG_WIDTH))
            .child(form.clone())
            .on_ok(move |_, _, cx| enter.update(cx, |f, cx| f.submit(cx)))
            .footer(h_flex().w_full().children(delete).child(buttons(
                Button::new("save-queue").label(button),
                move |cx| submit.update(cx, |f, cx| f.submit(cx)),
            )))
    });
}

struct Countdown(Entity<Power>);

impl Render for Countdown {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (then, left) = (self.0.read(cx).counting()).unwrap_or((Then::Nothing, 0));
        let what = if then == Then::ShutDown {
            "shuts down"
        } else {
            "goes to sleep"
        };
        div()
            .pt_2()
            .text_size(px(14.))
            .text_color(cx.theme().muted_foreground)
            .child(format!(
                "The queue is finished. The PC {what} in {}.",
                crate::format::count(left.into(), "second", "seconds")
            ))
    }
}

/// Shows the countdown. Closing it in any way cancels.
pub fn countdown(window: &mut Window, cx: &mut App) -> Option<DialogId> {
    let power = cx.global::<Luvea>().power.clone();
    let (then, _) = power.read(cx).counting()?;
    let view = cx.new(|cx| {
        cx.observe(&power, |_, _, cx| cx.notify()).detach();
        Countdown(power.clone())
    });
    let (title, now) = if then == Then::ShutDown {
        ("Shutting down soon", "Shut down now")
    } else {
        ("Going to sleep soon", "Sleep now")
    };
    Some(window.open_dialog(cx, move |dialog, _, _| {
        let power = power.clone();
        dialog
            .title(title)
            .w(px(DIALOG_WIDTH * 0.8))
            .overlay_closable(false)
            .child(view.clone())
            .on_close(|_, _, cx| power::cancel(cx))
            .footer(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("power-now").outline().label(now).on_click(
                        move |_, _, cx| {
                            power.update(cx, Power::now);
                        },
                    ))
                    .child(
                        Button::new("power-cancel")
                            .primary()
                            .label("Cancel")
                            // The window closes this dialog once the
                            // countdown is gone. `on_close` isn't called here.
                            .on_click(|_, _, cx| power::cancel(cx)),
                    ),
            )
    }))
}

/// What happens to a download added to this queue.
pub fn waiting_text(q: &Queue) -> String {
    if q.running {
        return "The queue is running, so it starts when there's room.".into();
    }
    match &q.plan.schedule {
        Some(s) => format!("{}.", model::schedule_text(s, platform::uses_24_hours())),
        None => "It waits until you start the queue.".into(),
    }
}
