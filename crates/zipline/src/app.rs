//! The running app: one engine, one tray icon and at most one window.

use crate::{
    downloads::{Change, Downloads},
    format,
    model::{Status, display_name},
    platform,
    settings::{Settings, WindowPlace},
    theme,
    tray::{Command, Tray},
    ui::window::MainWindow,
};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, BorrowAppContext as _, Bounds, Entity, Global,
    SystemNotification, SystemNotificationAction, WindowBounds, WindowOptions, component::TitleBar,
    point, px, size,
};
use std::path::PathBuf;
use tokio::{runtime::Runtime, sync::mpsc::UnboundedReceiver};
use zipline_engine::{DownloadId, Engine, State};

pub const MIN_WIDTH: f32 = 720.;
pub const MIN_HEIGHT: f32 = 480.;

pub struct Zipline {
    pub downloads: Entity<Downloads>,
    pub settings: Settings,
    settings_path: PathBuf,
    window: Option<AnyWindowHandle>,
    /// A window has been asked for and isn't open yet.
    opening: bool,
    tray: Option<Tray>,
    /// Runs the engine. Dropped last.
    _runtime: Runtime,
}

impl Global for Zipline {}

pub fn start(
    engine: Engine,
    runtime: Runtime,
    settings: Settings,
    settings_path: PathBuf,
    tray: Option<Tray>,
    mut commands: UnboundedReceiver<Command>,
    cx: &mut App,
) {
    theme::init(cx);
    theme::apply(settings.appearance, cx);
    cx.set_reduce_motion(!platform::animations_enabled());

    let downloads = cx.new(|cx| Downloads::new(engine, cx));
    cx.subscribe(&downloads, |downloads, change, cx| match change {
        Change::Ended(id) => notify_ended(&downloads, *id, cx),
        Change::List | Change::Progress => update_tray(&downloads, cx),
        Change::Error(_) => {}
    })
    .detach();

    cx.set_global(Zipline {
        downloads,
        settings,
        settings_path,
        window: None,
        opening: false,
        tray,
        _runtime: runtime,
    });

    cx.on_system_notification_response(|response, cx| {
        let id = response.tag.strip_prefix("download-");
        let info = id.and_then(|id| id.parse().ok()).and_then(|id| {
            let downloads = &cx.global::<Zipline>().downloads;
            downloads.read(cx).get(DownloadId(id)).cloned()
        });
        let file = info.and_then(|d| Some(d.dir.join(d.name?)));
        match (response.action_id.as_deref(), file) {
            (Some("open"), Some(file)) => cx.open_with_system(&file),
            (Some("folder"), Some(file)) => cx.reveal_path(&file),
            _ => show(cx),
        }
    });

    cx.spawn(async move |cx| {
        while let Some(command) = commands.recv().await {
            cx.update(|cx| {
                let downloads = cx.global::<Zipline>().downloads.clone();
                match command {
                    Command::Open => show(cx),
                    Command::PauseAll => downloads.update(cx, |d, cx| {
                        d.pause(d.ids(State::Active), cx);
                    }),
                    Command::ResumeAll => downloads.update(cx, |d, cx| {
                        d.resume(d.ids(State::Paused), cx);
                    }),
                    Command::Quit => quit(cx),
                }
            });
        }
    })
    .detach();
}

/// Opens the window, or brings it to the front.
pub fn show(cx: &mut App) {
    let app = cx.global::<Zipline>();
    if let Some(window) = app.window
        && window
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    if cx.global::<Zipline>().opening {
        return;
    }
    let place = cx.global::<Zipline>().settings.window;
    let options = WindowOptions {
        window_bounds: Some(window_bounds(place, cx)),
        window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
        ..TitleBar::window_options()
    };
    cx.update_global::<Zipline, _>(|app, _| app.opening = true);
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        window.set_window_title("Zipline");
        window.on_window_should_close(cx, |window, cx| {
            closing(window, cx);
            true
        });
        cx.new(|cx| MainWindow::new(window, cx))
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        cx.update(|cx| {
            cx.update_global::<Zipline, _>(|app, _| {
                app.opening = false;
                match result {
                    Ok((window, _)) => app.window = Some(window),
                    Err(e) => tracing::error!("window didn't open: {e:#}"),
                }
            });
            cx.activate(true);
        });
    })
    .detach();
}

/// The saved place if it is still on a screen, otherwise the middle.
fn window_bounds(place: Option<WindowPlace>, cx: &App) -> WindowBounds {
    if let Some(p) = place {
        let bounds = Bounds::new(
            point(px(p.x), px(p.y)),
            size(px(p.width.max(MIN_WIDTH)), px(p.height.max(MIN_HEIGHT))),
        );
        let title = bounds.origin + point(px(60.), px(16.));
        if cx.displays().iter().any(|d| d.bounds().contains(&title)) {
            return if p.maximized {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            };
        }
    }
    WindowBounds::centered(None, size(px(1080.), px(680.)), cx)
}

fn closing(window: &mut gpui_kit::Window, cx: &mut App) {
    let (bounds, maximized) = match window.window_bounds() {
        WindowBounds::Windowed(b) => (b, false),
        WindowBounds::Maximized(b) | WindowBounds::Fullscreen(b) => (b, true),
    };
    update_settings(cx, |s| {
        s.window = Some(WindowPlace {
            x: bounds.origin.x.into(),
            y: bounds.origin.y.into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
            maximized,
        });
    });
    cx.update_global::<Zipline, _>(|app, _| app.window = None);
    commit_removals(cx);

    let app = cx.global::<Zipline>();
    if !app.settings.keep_running || app.tray.is_none() {
        cx.defer(quit);
    } else if !app.settings.told_about_tray {
        update_settings(cx, |s| s.told_about_tray = true);
        cx.show_system_notification(SystemNotification {
            tag: "tray".into(),
            title: "Zipline is still running".into(),
            body: "Downloads continue. Use the icon by the clock to open or quit Zipline.".into(),
            actions: Vec::new(),
        });
    }
}

/// The Undo message is gone, so hidden rows really leave the list.
pub fn commit_removals(cx: &mut App) {
    let downloads = cx.global::<Zipline>().downloads.clone();
    downloads.update(cx, |d, cx| d.remove(d.hidden(), cx));
}

pub fn quit(cx: &mut App) {
    let downloads = cx.global::<Zipline>().downloads.read(cx);
    let (engine, hidden) = (downloads.engine().clone(), downloads.hidden());
    let save = cx.background_spawn(async move {
        for id in hidden {
            engine.remove(id).await.ok();
        }
        engine.shutdown().await;
    });
    cx.spawn(async move |cx| {
        save.await;
        cx.update(|cx| {
            // Takes the icon away now, rather than when the mouse passes it.
            cx.update_global::<Zipline, _>(|app, _| app.tray = None);
            cx.quit();
        });
    })
    .detach();
}

pub fn update_settings(cx: &mut App, change: impl FnOnce(&mut Settings)) {
    cx.update_global::<Zipline, _>(|app, _| {
        let before = app.settings.clone();
        change(&mut app.settings);
        if app.settings != before
            && let Err(e) = app.settings.save(&app.settings_path)
        {
            tracing::error!("settings weren't saved: {e}");
        }
    });
}

pub fn settings(cx: &App) -> &Settings {
    &cx.global::<Zipline>().settings
}

pub fn folder(cx: &App) -> PathBuf {
    (settings(cx).folder.clone()).unwrap_or_else(platform::downloads_folder)
}

fn update_tray(downloads: &Entity<Downloads>, cx: &mut App) {
    let (mut active, mut speed) = (0, 0);
    for d in downloads.read(cx).rows() {
        if d.state == State::Active {
            active += 1;
            speed += d.speed;
        }
    }
    let text = if active == 0 {
        "Zipline".into()
    } else {
        format!("Zipline: {active} active, {}", format::speed(speed))
    };
    cx.update_global::<Zipline, _>(|app, _| {
        if let Some(tray) = &mut app.tray {
            tray.set_tooltip(text);
        }
    });
}

fn notify_ended(downloads: &Entity<Downloads>, id: DownloadId, cx: &mut App) {
    let app = cx.global::<Zipline>();
    // In front of the user already, so the list says it.
    let watching = app.window.is_some() && cx.active_window() == app.window;
    if !app.settings.notify || watching {
        return;
    }
    let Some(d) = downloads.read(cx).get(id) else {
        return;
    };
    let status = Status::of(d);
    let action = |id: &'static str, label: &'static str| SystemNotificationAction {
        id: id.into(),
        label: label.into(),
    };
    let (title, body, actions) = if status == Status::Finished {
        let size = d.total.map(format::size).unwrap_or_default();
        (
            "Download finished".to_owned(),
            format!("{}\n{size}", display_name(d)),
            vec![action("open", "Open"), action("folder", "Open folder")],
        )
    } else {
        let why = d.failure.as_ref().map_or("", |f| f.message.as_str());
        (
            format!("Download stopped: {}", status.label().to_lowercase()),
            format!("{}\n{why}", display_name(d)),
            Vec::new(),
        )
    };
    cx.show_system_notification(SystemNotification {
        tag: format!("download-{}", id.0).into(),
        title: title.into(),
        body: body.into(),
        actions,
    });
}
