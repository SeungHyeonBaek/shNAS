mod config;
mod db;
mod http_clients;
mod content_identity;
mod catalog;
mod storage_backend;
mod perf;
mod scheduler;
mod security;
mod auth;
mod passkeys;
mod files;
mod mutations;
mod uploads;
mod shares;
mod control;
mod vault;
mod snapshots;
mod backup;
mod maintenance;
mod lifecycle;
mod resource_limits;
mod storage_health;
mod media;
mod documents;
mod editors;
mod pdf_tools;
mod paths;
mod server;
mod webdav;
mod workers;
mod sync_client;
mod sync_catalog;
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
        "catalog-worker" => workers::run_catalog().await,
        "catalog-worker-once" => workers::run_catalog_once().await,
        "maintenance" => workers::run_maintenance(args.collect()).await,
        "snapshot-schedules-run-once" => {
            let config=config::Config::load()?;db::ensure_current_schema(&config)?;
            println!("{}",serde_json::to_string_pretty(&workers::run_snapshot_schedules_once(&config)?)?);
            Ok(())
        },
        "recovery-check" => {
            let config=config::Config::load()?;
            println!("{}",serde_json::to_string_pretty(&lifecycle::status(&config))?);
            Ok(())
        },
        "emergency-readonly" => {
            let config=config::Config::load()?;
            match args.next().as_deref().unwrap_or("status") {
                "status" => println!("{}",serde_json::to_string_pretty(&lifecycle::status(&config))?),
                "on" => {let marker=lifecycle::activate(&config,"manual",args.next().as_deref().unwrap_or("manual"))?;let samba=maintenance::set_ungated_read_only(true)?;println!("{}",serde_json::to_string_pretty(&serde_json::json!({"marker":marker,"samba":samba}))?)},
                "off" => {let cleared=lifecycle::clear_if_safe(&config)?;let samba=maintenance::set_ungated_read_only(false)?;println!("{}",serde_json::to_string_pretty(&serde_json::json!({"recovery":cleared,"samba":samba}))?)},
                _ => bail!("invalid-emergency-readonly-command"),
            }; Ok(())
        },
        "lifecycle-shutdown" => {
            let config=config::Config::load()?;
            db::ensure_current_schema(&config)?;
            let reason=args.next().unwrap_or_else(||"operator".into());
            println!("{}",serde_json::to_string_pretty(&lifecycle::quiesce_for_shutdown(&config,&reason)?)?);
            Ok(())
        },
        "storage-health" => {
            let config=config::Config::load()?;
            db::ensure_current_schema(&config)?;
            println!("{}",serde_json::to_string_pretty(&control::disk_snapshot(&config)?)?);
            Ok(())
        },
        "snapshot-reconcile" => {
            let config=config::Config::load()?;
            db::ensure_current_schema(&config)?;
            let catalog=snapshots::reconcile(&config)?;
            let restores=snapshots::reconcile_restore_journals(&config)?;
            println!("{}",serde_json::to_string_pretty(&serde_json::json!({"v":1,"catalog":catalog,"restores":restores}))?);
            Ok(())
        },
        "sync" => match sync_client::run(args.collect()).await {
            Ok(()) => Ok(()),
            Err(error) => { eprintln!("shNAS sync: {error}"); std::process::exit(1) }
        },
        "docrender" => docrender::run().await,
        other => bail!("unknown shNAS command: {other}"),
    }
}
