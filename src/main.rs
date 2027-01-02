#![allow(dead_code)]
mod altmount;
mod app;
mod backup;
mod cards;
mod catalog;
mod config;
mod db;
mod import;
mod indexers;
mod jobs;
mod library;
mod matching;
mod measure;
mod meta;
mod model;
mod names;
mod nightly;
mod people;
mod playback;
mod relay;
mod search;
mod server;
mod setup;
mod sports;
mod streams;
mod usenet;
mod web;

use std::{io::IsTerminal, net::SocketAddr};

use anyhow::{Result, bail};

/// The image's own allocator lets one thread in at a time, and every row and
/// page is thousands of small texts.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Docker asks this; the image has no other program to ask with.
async fn healthcheck(listen: &str) -> Result<()> {
    let mut address: SocketAddr = listen.parse()?;
    if address.ip().is_unspecified() {
        address.set_ip(std::net::Ipv4Addr::LOCALHOST.into());
    }
    let client = reqwest::Client::builder().no_proxy().timeout(std::time::Duration::from_secs(3)).build()?;
    client.get(format!("http://{address}/healthz")).send().await?.error_for_status()?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_ansi(std::io::stdout().is_terminal())
        .init();
    let path = backup::config_path();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|s| s == "usenet-poc") {
        return usenet::poc::run(&args[1..]).await;
    }
    if let ["relay", listen, upstream] = args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        return relay::serve(listen.parse()?, upstream.parse()?).await;
    }
    // Before anything is read or opened: the settings may be what is broken.
    if let ["verify-backup", file] = args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        println!("{}", backup::verify(file.as_ref())?);
        return Ok(());
    }
    if let ["restore", file] = args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        println!("{}", backup::restore(file.as_ref(), &path)?);
        return Ok(());
    }
    let new = setup::enabled() && (args.is_empty() || args == ["serve"]) && !path.try_exists()?;
    if new {
        setup::create(&path)?;
    }
    let config = config::Config::load(&path)?;
    if args == ["healthcheck"] {
        return healthcheck(&config.listen).await;
    }
    std::fs::create_dir_all(&config.data_dir)?;
    if args.first().is_some_and(|s| s == "usenet-providers") {
        let stdin = std::io::stdin();
        anyhow::ensure!(!stdin.is_terminal(), "Brug en pipe eller omdirigér stdin fra en beskyttet fil.");
        return usenet::providers::command(&config, &args[1..], stdin.lock());
    }
    let db = db::Db::open(&config.data_dir.join("mm.sqlite"))?;
    let app = app::App::new(config, db);
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] | ["serve"] => {}
        ["import", folder] => {
            println!("{}", import::run(&app, folder.as_ref())?);
            return Ok(());
        }
        ["build-catalog"] => {
            println!("{}", serde_json::to_string_pretty(&catalog::build::run(&app).await?)?);
            return Ok(());
        }
        ["backup"] => {
            println!("{}", backup::run(&app).await?.0.display());
            return Ok(());
        }
        _ => bail!(
            "usage: mm [serve | usenet-providers set HOST PORT CONNECTIONS | import <folder> | build-catalog | backup | verify-backup <file> | restore <file> | healthcheck | relay <listen-port> <upstream-port>]"
        ),
    }
    if new && people::all(&app)?.is_empty() {
        people::add(&app, "Hjem", model::Profile::Main, None)?;
    }
    let listener = tokio::net::TcpListener::bind(&app.config.listen).await?;
    tracing::info!(address = %app.config.listen, "ready");
    tokio::spawn(jobs::forever(app.clone()));
    tokio::spawn(catalog::personal::episodes::refresh_forever(app.clone()));
    let service = server::router(app).into_make_service_with_connect_info::<SocketAddr>();
    let stop = std::sync::Arc::new(tokio::sync::Notify::new());
    let stopping = stop.clone();
    let serve = axum::serve(listener, service).with_graceful_shutdown(async move {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
        tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
        stopping.notify_one();
    });
    // A playing film would hold a restart up for hours.
    tokio::select! {
        ended = serve.into_future() => ended?,
        _ = async { stop.notified().await; tokio::time::sleep(std::time::Duration::from_secs(5)).await } => {}
    }
    Ok(())
}
