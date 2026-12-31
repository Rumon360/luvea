//! The icon beside the clock. It keeps Luvea reachable with no window open.

use anyhow::Result;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

const ICON: &[u8] = include_bytes!("../assets/tray.rgba");

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    Open,
    PauseAll,
    ResumeAll,
    ToggleLimit,
    Quit,
}

pub struct Tray {
    icon: TrayIcon,
    tooltip: String,
    limit: CheckMenuItem,
}

impl Tray {
    /// Must be called on the interface thread, which delivers its events.
    pub fn new(send: UnboundedSender<Command>) -> Result<Self> {
        let items = [
            ("Open Luvea", Command::Open),
            ("Pause all", Command::PauseAll),
            ("Resume all", Command::ResumeAll),
            ("Quit", Command::Quit),
        ]
        .map(|(text, command)| (MenuItem::new(text, true, None), command));

        let limit = CheckMenuItem::new("Limit speed", true, false, None);
        let menu = Menu::new();
        for (ix, (item, _)) in items.iter().enumerate() {
            if ix == 3 {
                menu.append(&limit)?;
            }
            if ix == 1 || ix == 3 {
                menu.append(&PredefinedMenuItem::separator())?;
            }
            menu.append(item)?;
        }
        let limit_id = limit.id().clone();
        let commands = items.map(|(item, command)| (item.id().clone(), command));
        let clicks = send.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            if e.id == limit_id {
                send.send(Command::ToggleLimit).ok();
            } else if let Some((_, command)) = commands.iter().find(|(id, _)| *id == e.id) {
                send.send(*command).ok();
            }
        })));
        TrayIconEvent::set_event_handler(Some(move |e| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                clicks.send(Command::Open).ok();
            }
        }));

        let icon = TrayIconBuilder::new()
            .with_icon(Icon::from_rgba(ICON.to_vec(), 32, 32)?)
            .with_tooltip("Luvea")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;
        Ok(Self {
            icon,
            tooltip: "Luvea".into(),
            limit,
        })
    }

    pub fn show_limit(&self, speed: &str, on: bool) {
        self.limit.set_text(format!("Limit speed to {speed}"));
        self.limit.set_checked(on);
    }

    pub fn set_tooltip(&mut self, text: String) {
        if self.tooltip != text {
            self.icon.set_tooltip(Some(&text)).ok();
            self.tooltip = text;
        }
    }
}
