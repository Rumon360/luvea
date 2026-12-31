#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod downloads;
mod format;
mod icons;
mod model;
mod platform;
mod power;
mod settings;
mod theme;
mod tray;
mod ui;
mod update;

use anyhow::{Context as _, Result};
use gpui_kit::QuitMode;
use luvea_engine::{Engine, EngineConfig};
use settings::Settings;
use tokio::sync::mpsc;
use tray::{Command, Tray};

fn main() {
    if let Err(e) = run() {
        platform::alert(&format!("Luvea can't open.\n\n{e:#}"));
    }
}

fn run() -> Result<()> {
    let hidden = std::env::args().any(|a| a == "--hidden");
    let data = platform::data_folder()?;
    std::fs::create_dir_all(&data).context("creating the data folder")?;
    let Some(instance) = platform::Instance::claim(&data)? else {
        return Ok(());
    };
    let settings_path = data.join("settings.json");
    let settings = Settings::load(&settings_path);

    // Two threads carry several gigabits a second, and each costs memory.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("engine")
        .enable_all()
        .build()?;
    let engine = {
        let _inside = runtime.enter();
        Engine::open(EngineConfig {
            data_dir: data,
            settings: luvea_engine::Settings {
                connections: settings.connections,
                ..Default::default()
            },
            speed_limit: settings.speed_limit,
        })
    }
    .map_err(|e| anyhow::anyhow!(e.message))?;

    let (send, commands) = mpsc::unbounded_channel();
    let open = send.clone();
    instance.on_open(move || {
        open.send(Command::Open).ok();
    });

    gpui_kit::application()
        .with_assets(icons::LuveaAssets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.set_app_identity("Luvea.Luvea", "Luvea");
            let tray = Tray::new(send)
                .inspect_err(|e| tracing::error!("no tray icon: {e:#}"))
                .ok();
            let no_tray = tray.is_none();
            app::start(engine, runtime, settings, settings_path, tray, commands, cx);
            ui::init(cx);
            if !hidden || no_tray {
                app::show(cx);
            }
        });
    Ok(())
}
