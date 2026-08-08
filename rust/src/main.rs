mod config;
mod db;
mod security;
mod auth;
mod files;
mod mutations;
mod uploads;
mod shares;
mod control;
mod vault;
mod snapshots;
mod backup;
mod maintenance;
mod media;
mod documents;
mod editors;
mod pdf_tools;
mod paths;
mod server;
mod webdav;
mod workers;
mod sync_client;
mod docrender;

use anyhow::{bail, Result};

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref().unwrap_or("server") {
        "server" => server::run().await,
        "webdav" => webdav::run().await,
        "notification-worker" => workers::run_notification().await,
        "notification-worker-once" => workers::run_notification_once().await,
        "archive-dedup-worker" => workers::run_archive_dedup().await,
        "archive-dedup-worker-once" => workers::run_archive_once().await,
        "media-worker" => workers::run_media().await,
        "media-worker-once" => workers::run_media_once().await,
        "maintenance" => workers::run_maintenance(args.collect()).await,
        "maintenance-test-once" => workers::run_maintenance_once_test().await,
        "sync" => match sync_client::run(args.collect()).await {
            Ok(()) => Ok(()),
            Err(error) => { eprintln!("shNAS sync: {error}"); std::process::exit(1) }
        },
        "docrender" => docrender::run().await,
        "backup-test-create" => backup::test_create(args.collect()).await,
        "backup-test-restore" => backup::test_restore(args.collect()).await,
        "backup-test-finalize" => backup::test_finalize(args.collect()),
        "backup-test-recover" => backup::test_recover(args.collect()),
        other => bail!("unknown shNAS command: {other}"),
    }
}
