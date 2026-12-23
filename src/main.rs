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
mod search;
mod server;
mod sports;
mod streams;
mod web;

use std::{net::SocketAddr, path::PathBuf};

use anyhow::{Result, bail};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let path = PathBuf::from(std::env::var("MM_CONFIG").unwrap_or_else(|_| "/data/config.toml".into()));
    let config = config::Config::load(&path)?;
    std::fs::create_dir_all(&config.data_dir)?;
    let db = db::Db::open(&config.data_dir.join("mm.sqlite"))?;
    let app = app::App::new(config, db);
    let args: Vec<String> = std::env::args().skip(1).collect();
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
            println!("{}", backup::run(&app).await?.display());
            return Ok(());
        }
        _ => bail!("usage: mm [serve | import <folder> | build-catalog | backup]"),
    }
    let listener = tokio::net::TcpListener::bind(&app.config.listen).await?;
    tracing::info!(address = %app.config.listen, "ready");
    tokio::spawn(jobs::forever(app.clone()));
    let service = server::router(app).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, service)
        .with_graceful_shutdown(async {
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
            tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
        })
        .await?;
    Ok(())
}
