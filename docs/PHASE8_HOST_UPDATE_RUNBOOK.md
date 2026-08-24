# shNAS Phase 8 — Shared-host Update / Reboot Runbook

This host is shared infrastructure. shNAS release work must not turn a package update into an unreviewed outage for unrelated workloads.

## Current read-only audit — 2026-08-13 09:46 KST

- reboot required: **no**
- `unattended-upgrades`: enabled / active
- `cloudflared.service`: enabled / active
- `cloudflared-update.timer`: not enabled at boot, but currently active
- APT reports 14 upgradable packages, including Tailscale 1.102.2 from installed 1.98.10.
- `cloudflared-update.service` still runs `cloudflared update`. Package-managed cloudflared reports that this self-update path is not the correct package-manager update mechanism, so the unit must not be treated as a reliable updater.
- The host has previously been identified as shared with Project VOID. shNAS must not edit public firewall/port ownership for the 7777–7786 range without a separate ownership review. The 09:46 TCP-listener check did not show an active listener in that range; absence of a listener does not transfer ownership to shNAS.

No package was upgraded and no reboot was performed during Phase 8.

## Pre-update gate

Before a host update or reboot:

1. Record current shNAS image IDs, DB schema/users/`quick_check`, restart counts, filesystem usage, storage error counter, Tailscale status, cloudflared status, and other owned services on the host.
2. Verify there is a fresh shNAS SQLite online-backup rollback bundle and a recent restore-drill proof.
3. Inventory unrelated services/listeners and obtain ownership approval for any shared workload affected by reboot/network/firewall changes.
4. Run `apt-get -s upgrade` or equivalent simulation first; review removals, kernel/network/Tailscale changes, and service restart impact.
5. Do not combine a shNAS application/schema migration and a host kernel/network upgrade into one rollback domain. Perform them as separate maintenance transactions.

## Package update transaction

1. Quiesce shNAS writers with the existing maintenance/clean-shutdown mechanism when the update can restart Docker, networking, storage, or the host.
2. Apply only the reviewed package set.
3. If cloudflared is package-managed, update it through its actual package source/package manager. Do not rely on `cloudflared update` from the current self-update unit.
4. Reboot only when package policy requires it or the reviewed maintenance explicitly calls for it.
5. After networking returns, validate Tailscale reachability before declaring shNAS available externally.

## Post-update health gate

Require all of the following before closing maintenance:

- shNAS web healthy, controller running, unexpected restart count unchanged;
- `/api/health` status acceptable and DB `quick_check=ok`;
- DB schema and user count unchanged unless the application release separately declared a migration;
- WebDAV/SMB/document services reachable as applicable;
- observability collector/timer success;
- raw storage I/O error counter has no unexpected delta;
- cloudflared and Tailscale healthy;
- unrelated shared services identified in preflight are back in their expected state.

If the application image changed during a separate release, use the Phase8 staged/migration/rollback gates for that change. If the DB schema changed, image-only rollback is not automatically safe.

## Rollback boundary

Host rollback and shNAS image rollback are separate operations:

- application candidate health failure with unchanged schema → previous stable image may be restored after the Phase8 rollback gate;
- schema-changing application release → image-only rollback is blocked; use the pre-migration DB rollback bundle under maintenance;
- host package/network regression → restore the reviewed package/network configuration independently; do not rewrite shNAS DB state merely to compensate for a host issue.

This runbook intentionally leaves the actual shared-host package upgrade/reboot as a separately scheduled infrastructure change rather than a Phase8 application-release side effect.
