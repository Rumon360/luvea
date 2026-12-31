//! A small front end for the engine, for testing and scripts.

use luvea_engine::{DownloadInfo, Engine, EngineConfig, Event, NewDownload, Settings, State};
use std::{io::Write, path::PathBuf, process::ExitCode};
use url::Url;

const HELP: &str = "\
Usage:
  luvea-cli get <link> [--dir <folder>] [--data <folder>] [--connections <1-32>]
  luvea-cli resume [--data <folder>]

Ctrl+C saves progress. Run `resume` with the same --data folder to continue.";

struct Args {
    link: Option<Url>,
    dir: PathBuf,
    data: PathBuf,
    connections: Option<u8>,
}

fn parse() -> Result<Args, String> {
    let mut words = std::env::args().skip(1);
    let link = match words.next().as_deref() {
        Some("get") => {
            let link = words.next().ok_or("Add a link after `get`.")?;
            Some(Url::parse(&link).map_err(|_| format!("Not a valid link: {link}"))?)
        }
        Some("resume") => None,
        _ => return Err(HELP.into()),
    };
    let mut args = Args {
        link,
        dir: ".".into(),
        data: std::env::temp_dir().join("luvea-cli"),
        connections: None,
    };
    while let Some(flag) = words.next() {
        let value = words.next().ok_or(format!("Add a value after {flag}."))?;
        match flag.as_str() {
            "--dir" => args.dir = value.into(),
            "--data" => args.data = value.into(),
            "--connections" => {
                let n = value.parse().ok().filter(|n| (1..=32).contains(n));
                args.connections = Some(n.ok_or("Choose 1 to 32 connections.")?);
            }
            _ => return Err(format!("Unknown option {flag}.\n\n{HELP}")),
        }
    }
    args.dir = std::path::absolute(args.dir).map_err(|e| e.to_string())?;
    Ok(args)
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<bool, String> {
    let args = parse()?;
    let engine = Engine::open(EngineConfig {
        data_dir: args.data,
        settings: Settings::default(),
        speed_limit: None,
    })
    .map_err(|e| e.to_string())?;
    let mut events = engine.subscribe();
    if let Some(link) = args.link {
        let mut new = NewDownload::new(link, args.dir);
        new.connections = args.connections;
        engine.add(new).map_err(|e| e.to_string())?;
    }
    while engine.list().iter().any(|i| i.state == State::Active) {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                engine.shutdown().await;
                println!("\nProgress saved.");
                return Ok(false);
            }
            // Missed events don't matter, because the list is read afresh.
            event = events.recv() => if let Ok(Event::Progress(_)) = event {
                print_progress(&engine.list());
            }
        }
    }
    println!();
    let mut ok = true;
    for i in engine.list() {
        let name = i.name.as_deref().unwrap_or(i.url.as_str());
        match i.failure {
            Some(f) => {
                ok = false;
                eprintln!("{name}: {f}");
            }
            None => println!("{}", i.dir.join(name).display()),
        }
    }
    Ok(ok)
}

fn print_progress(list: &[DownloadInfo]) {
    let active: Vec<_> = list.iter().filter(|i| i.state == State::Active).collect();
    let received: u64 = active.iter().map(|i| i.received).sum();
    let speed: u64 = active.iter().map(|i| i.speed).sum();
    let connections: usize = active.iter().map(|i| i.connections).sum();
    let total: Option<u64> = active.iter().map(|i| i.total).sum();
    let mb = |b: u64| b as f64 / 1e6;
    let of = total.map_or(String::new(), |t| format!(" of {:.1}", mb(t)));
    print!(
        "\r{:.1}{of} MB, {:.1} MB/s, {connections} connections    ",
        mb(received),
        mb(speed)
    );
    let _ = std::io::stdout().flush();
}
