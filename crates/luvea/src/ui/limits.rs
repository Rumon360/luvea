//! Menus and the dialog for choosing a speed limit.

use super::add::{DIALOG_WIDTH, buttons, error_note, field};
use crate::{format, model::read_speed};
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Window,
    component::{
        WindowExt as _,
        button::Button,
        input::{Input, InputState},
        menu::{PopupMenu, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    px,
};
use std::{cell::Cell, rc::Rc};

const KB: u64 = 1024;
const PRESETS: [u64; 6] = [
    256 * KB,
    512 * KB,
    1024 * KB,
    2 * 1024 * KB,
    5 * 1024 * KB,
    10 * 1024 * KB,
];

pub type Choose = Rc<dyn Fn(Option<u64>, &mut App)>;

pub fn menu(menu: PopupMenu, current: Option<u64>, choose: &Choose) -> PopupMenu {
    let item = |label: String, limit: Option<u64>| {
        let choose = choose.clone();
        PopupMenuItem::new(label)
            .checked(limit == current)
            .on_click(move |_, _, cx| choose(limit, cx))
    };
    let own = current.filter(|c| !PRESETS.contains(c));
    let custom = choose.clone();
    menu.item(item("No limit".into(), None))
        .separator()
        .map(|m| {
            (PRESETS.into_iter().chain(own)).fold(m, |m, limit| {
                m.item(item(format::limit(limit), Some(limit)))
            })
        })
        .separator()
        .item(
            PopupMenuItem::new("Custom…")
                .on_click(move |_, window, cx| ask(current, custom.clone(), window, cx)),
        )
}

struct Form {
    speed: Entity<InputState>,
    choose: Choose,
    error: Option<SharedString>,
}

impl Form {
    fn submit(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(speed) = read_speed(&self.speed.read(cx).value()) else {
            self.error = Some("Enter a speed of at least 10 KB, such as 2 MB or 500 KB.".into());
            cx.notify();
            return false;
        };
        (self.choose.clone())(Some(speed), cx);
        true
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .pt_2()
            .gap_1p5()
            .text_size(px(14.))
            .child(field(
                "Most it may use each second",
                Input::new(&self.speed).aria_label("Speed limit"),
            ))
            .when_some(self.error.clone(), |f, e| f.child(error_note(e, cx)))
    }
}

fn ask(current: Option<u64>, choose: Choose, window: &mut Window, cx: &mut App) {
    let text = current.map(|c| format::limit(c).replace("/s", ""));
    let form = cx.new(|cx| Form {
        speed: cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("2 MB")
                .default_value(text.unwrap_or_default())
        }),
        choose,
        error: None,
    });
    let first = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            let speed = form.read(cx).speed.clone();
            speed.focus_handle(cx).focus(window, cx);
        }
        let (submit, enter) = (form.clone(), form.clone());
        dialog
            .title("Limit speed")
            .w(px(DIALOG_WIDTH * 0.75))
            .child(form.clone())
            .on_ok(move |_, _, cx| enter.update(cx, |f, cx| f.submit(cx)))
            .footer(buttons(
                Button::new("set-limit").label("Limit speed"),
                move |cx| submit.update(cx, |f, cx| f.submit(cx)),
            ))
    });
}
