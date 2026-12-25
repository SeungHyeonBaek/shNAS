mod account_reset;
mod albums;
mod antivirus;
mod app_center_proxy;
mod apps;
mod archive_jobs;
mod audit_chain;
mod auth;
mod backup;
mod backup_connections;
mod buffer_pool;
mod catalog;
mod catalog_watcher;
mod comments;
mod components;
mod config;
mod confine;
mod content_identity;
mod control;
mod db;
mod derivative_cache;
mod dlna;
mod dlna_library;
mod dlna_server;
mod docker_api;
mod docker_helper;
mod docrender;
mod document_extract;
mod documents;
mod editors;
mod federation;
mod federation_open;
mod files;
mod fulltext;
mod google_calendar;
#[cfg(test)]
mod hardening_tests;
mod http_clients;
mod http_file;
mod jobs;
mod ldap;
mod lifecycle;
mod link_rules;
mod maintenance;
mod media;
mod mutations;
mod names;
mod namespace_move;
mod nfs;
mod nfs_server;
mod nfs_tree;
mod office_sessions;
mod oidc;
mod operations;
mod passkeys;
mod paths;
mod pdf_tools;
mod perf;
mod photo_library;
mod photo_map;
mod pimdav;
mod places;
#[cfg(test)]
mod public_contract_tests;
mod public_files;
mod public_origin;
mod ransomware;
mod recover;
mod recovery_evidence;
mod recovery_kit;
mod render_process;
mod renderer_sandbox;
mod resource_limits;
mod retention;
mod scheduler;
mod security;
#[cfg(test)]
mod security_boundary_tests;
mod security_stepup;
mod server;
mod sftp;
mod sftp_protocol;
mod sftp_rsync;
mod sftp_server;
mod sftp_session;
mod shares;
mod smb;
mod smtp;
mod snapshots;
mod ssh_key;
mod storage_backend;
mod storage_health;
mod storage_pools;
mod sync_catalog;
// Shared with clients/sync-cli, which uses the parts the server does not.
#[allow(dead_code)]
mod sync_client;
mod sync_enrollment;
mod sync_feed;
mod sync_replace;
mod sync_tokens;
mod system_update;
mod unpack;
mod uploads;
mod vault;
mod webdav;
mod webdav_propfind_cache;
mod webpush;
mod workers;

use anyhow::{Result, bail};

// The release image links against musl, whose malloc takes a global lock and returns memory
// eagerly. mimalloc keeps thread-local heaps, which matters for a server that serves many
// concurrent requests on a multi-threaded Tokio runtime.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> Result<()> {
    // The parser child is launched after sandbox installation. It needs no
    // server configuration, secrets, database or multithreaded Tokio runtime.
    let mut child_args = std::env::args().skip(1);
    match child_args.next().as_deref() {
        Some("document-extract") => return document_extract::run_cli(child_args.collect()),
        // sshd starts this program as the shell of everybody who signs in, with its own `ForceCommand`.
        Some("-c") if child_args.next().as_deref() == Some("sftp-attach") => {
            std::process::exit(sftp_session::attach().unwrap_or(1))
        }
        Some("-c") => std::process::exit(1),
        Some("sftp-worker") => return sftp_session::worker(),
        Some("rsync-worker") => return sftp_rsync::worker(child_args.next().unwrap_or_default().as_ref()),
        Some("sftp-clean") => return sftp_session::clean(child_args.collect()),
        _ => {}
    }
    // SAFETY: the first thread is still the only one.
    unsafe { components::prepare_environment() };
    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(run())
}

async fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref().unwrap_or("server") {
        "version-info" => {
            println!("{}", operations::version());
            Ok(())
        }
        "migrate" => {
            let config = config::Config::load()?;
            db::ensure_current_schema(&config)?;
            println!("{}", operations::version());
            Ok(())
        }
        "healthcheck" => {
            operations::healthcheck(&args.next().ok_or_else(|| anyhow::anyhow!("healthcheck-role-required"))?)
        }
        "readiness" => {
            let config = config::Config::load()?;
            println!("{}", operations::readiness(&config)?);
            Ok(())
        }
        "recovery-report" => {
            let config = config::Config::load()?;
            println!("{}", recovery_evidence::report(&config)?);
            Ok(())
        }
        "quota-check" => {
            let config = config::Config::load()?;
            println!("{}", operations::quota_check(&config)?);
            Ok(())
        }
        "server" => server::run().await,
        "webdav" => {
            operations::start_dav_pulse();
            webdav::run().await
        }
        // Generate a VAPID key pair for web push. Without this an operator has
        // no way to produce NAS_VAPID_PRIVATE_KEY, and the private half must never
        // leave the machine, so it is printed here rather than fetched.
        "push-keygen" => webpush::keygen(),
        "notification-worker" => workers::run_notification().await,
        "notification-worker-once" => workers::run_notification_once().await,
        "archive-dedup-worker" => workers::run_archive_dedup().await,
        "archive-dedup-worker-once" => workers::run_archive_once().await,
        "media-worker" => workers::run_media().await,
        "media-worker-once" => workers::run_media_once().await,
        "catalog-worker" => workers::run_catalog().await,
        "catalog-worker-once" => workers::run_catalog_once().await,
        "docker-helper" => docker_helper::run_cli(),
        "nfs-server" => nfs_server::run().await,
        "nfs-healthcheck" => nfs_server::healthcheck(&nfs::directory()),
        "sftp-server" => sftp_server::run().await,
        "sftp-healthcheck" => sftp_server::healthcheck(),
        "dlna-server" => dlna_server::run().await,
        "dlna-healthcheck" => nfs_server::healthcheck(&dlna::directory()),
        "maintenance" => workers::run_maintenance(args.collect()).await,
        "snapshot-schedules-run-once" => {
            let config = config::Config::load()?;
            db::ensure_current_schema(&config)?;
            let cfg = config.clone();
            let result = scheduler::run_blocking(
                &config,
                "maintenance.snapshot",
                std::time::Duration::from_secs(30),
                move || workers::run_snapshot_schedules_once(&cfg),
            )
            .await?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            Ok(())
        }
        "recover" => recover::run_cli(args.collect()).await,
        "account-reset" => {
            let config = config::Config::load()?;
            db::ensure_current_schema(&config)?;
            account_reset::run_cli(&config, args.next())
        }
        "recovery-check" => {
            let config = config::Config::load()?;
            println!("{}", serde_json::to_string_pretty(&lifecycle::status(&config))?);
            Ok(())
        }
        "emergency-readonly" => {
            let config = config::Config::load()?;
            match args.next().as_deref().unwrap_or("status") {
                "status" => println!("{}", serde_json::to_string_pretty(&lifecycle::status(&config))?),
                "on" => {
                    let marker = lifecycle::activate(&config, "manual", args.next().as_deref().unwrap_or("manual"))?;
                    let samba = maintenance::set_ungated_read_only(true)?;
                    println!("{}", serde_json::to_string_pretty(&serde_json::json!({"marker":marker,"samba":samba}))?)
                }
                "off" => {
                    let cleared = lifecycle::clear_if_safe(&config)?;
                    let samba = maintenance::set_ungated_read_only(false)?;
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({"recovery":cleared,"samba":samba}))?
                    )
                }
                _ => bail!("invalid-emergency-readonly-command"),
            };
            Ok(())
        }
        "lifecycle-shutdown" => {
            let config = config::Config::load()?;
            db::ensure_current_schema(&config)?;
            let reason = args.next().unwrap_or_else(|| "operator".into());
            println!("{}", serde_json::to_string_pretty(&lifecycle::quiesce_for_shutdown(&config, &reason)?)?);
            Ok(())
        }
        "storage-health" => {
            let config = config::Config::load()?;
            db::ensure_current_schema(&config)?;
            println!("{}", serde_json::to_string_pretty(&control::disk_snapshot(&config)?)?);
            Ok(())
        }
        "storage-native" => storage_backend::native::run_cli(args.collect()).await,
        "namespace-move" => namespace_move::run_cli(args.collect()).await,
        // A purged owner leaves rows that no owner-scoped endpoint can reach, and the web
        // surface needs an admin session that may not be available during recovery. A
        // commercial appliance offers an offline consistency check for exactly this, so
        // the same repair is reachable from the console. Default is `check`: reporting is
        // safe, changing data is opt-in.
        "integrity" => {
            let config = config::Config::load()?;
            db::ensure_current_schema(&config)?;
            let report = match args.next().as_deref().unwrap_or("check") {
                "check" => control::repair_referential_orphans_report(&config, true)?,
                "repair" => control::repair_referential_orphans_report(&config, false)?,
                _ => bail!("invalid-integrity-command"),
            };
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        "storage-backend" => {
            let config = config::Config::load()?;
            db::ensure_current_schema(&config)?;
            let action = args.next().unwrap_or_else(|| "inspect".into());
            let raw = args.next().unwrap_or_else(|| config.root.to_string_lossy().into_owned());
            let path = std::path::PathBuf::from(raw);
            match action.as_str() {
                "inspect" => println!("{}", serde_json::to_string_pretty(&storage_backend::info(&path)?)?),
                "plan-snapshot" => {
                    let name = args.next().ok_or_else(|| anyhow::anyhow!("snapshot-name-required"))?;
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&storage_backend::plan(&path, "snapshot", Some(&name), None)?)?
                    )
                }
                "plan-scrub" => {
                    println!("{}", serde_json::to_string_pretty(&storage_backend::plan(&path, "scrub", None, None)?)?)
                }
                "plan-quota" => {
                    let bytes = args.next().ok_or_else(|| anyhow::anyhow!("quota-bytes-required"))?.parse::<u64>()?;
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&storage_backend::plan(&path, "quota", None, Some(bytes))?)?
                    )
                }
                "execute-snapshot" => {
                    let name = args.next().ok_or_else(|| anyhow::anyhow!("snapshot-name-required"))?;
                    let plan = storage_backend::plan(&path, "snapshot", Some(&name), None)?;
                    println!("{}", serde_json::to_string_pretty(&storage_backend::execute_privileged(&plan)?)?)
                }
                "execute-scrub" => {
                    let plan = storage_backend::plan(&path, "scrub", None, None)?;
                    println!("{}", serde_json::to_string_pretty(&storage_backend::execute_privileged(&plan)?)?)
                }
                _ => bail!("invalid-storage-backend-command"),
            };
            Ok(())
        }
        "snapshot-reconcile" => {
            let config = config::Config::load()?;
            db::ensure_current_schema(&config)?;
            let catalog = snapshots::reconcile(&config)?;
            let restores = snapshots::reconcile_restore_journals(&config)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({"v":1,"catalog":catalog,"restores":restores}))?
            );
            Ok(())
        }
        "sync" => match sync_client::run_with_token(args.collect(), None).await {
            Ok(()) => Ok(()),
            Err(error) => {
                eprintln!("shNAS sync: {error}");
                std::process::exit(1)
            }
        },
        "docrender" => docrender::run().await,
        other => bail!("unknown shNAS command: {other}"),
    }
}
