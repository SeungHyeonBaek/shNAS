# shNAS r145/r146 candidate execution plan

Last updated: 2026-08-28 KST
Status: active. Production is unchanged (exact r144 / schema54 / ext4).

This document replaces the per-feature checklists as the single execution
tracker for the accumulated source-only work. Release procedure stays in
`PHASE8_RELEASE_RUNBOOK.md`; long-term direction stays in
`SHNAS_MASTER_ROADMAP.md`; benchmark rationale stays in
`SHNAS_COMPETITIVE_PERFORMANCE_STRATEGY.md`.

## Why this plan exists

Eight feature layers now exist only in the working tree. None of them is in
production, so none of them currently improves shNAS against any competitor.
Closing that gap is the objective: turn the source work into one verified,
promotable candidate rather than an ever-growing pile of unreleased features.

| Layer | Schema | Competitive gap it closes | Source state |
| --- | --- | --- | --- |
| File comments + mentions | 55 | Nextcloud/Seafile collaboration | implemented |
| OIDC login/linking | 56 | oCIS/SFTPGo/Nextcloud SSO | implemented |
| Scoped sync tokens | 57 | desktop sync credentials | implemented |
| Document full-text search | 58 | Nextcloud/oCIS/Seafile search | implemented |
| LDAP / Active Directory | 59 | enterprise identity | implemented |
| Secure desktop sync pairing | 60 | mature sync client onboarding | implemented |
| Calendar/Contacts + CalDAV/CardDAV | 61 | Nextcloud/OxiCloud groupware | implemented |
| Server-to-server federation (OCM) | 62 | Nextcloud/oCIS federation | implemented |

## Non-negotiable boundaries

- [x] Production stays exact r144/schema54 until every gate below passes.
- [x] All new protocol surfaces default to disabled feature flags.
- [x] No production migration, deploy, restart, or feature enable performed.
- [x] Promotion requires a verified schema54 backup plus restore rehearsal.
      Done for schema61 and re-proven for schema62:
      `.ops-backups/20260828-r145b-rollback-rehearsal` and
      `.ops-backups/20260828-r146-rollback-rehearsal`.
- [ ] Promotion requires explicit operator authorization. **This is the only
      remaining blocker.** Every technical gate now passes.

Once a database reaches schema >54, image-only rollback to r144 is not valid.
The schema54 database bundle must be restored first. This is the single most
important operational consequence of this candidate.

## Phase A — Calendar/Contacts browser UI (complete)

Server APIs, DAV routing, strong ETags, revision journal and reports were
already implemented and unit-tested. The browser layer is now implemented too.

- [x] Expose `calendar`/`contacts` capabilities in the web bootstrap payload.
- [x] Hide all PIM navigation while the `pim` flag is disabled, and bounce an
      active PIM page back to Files if the capability disappears.
- [x] Calendar view: collection selector, month range paging, empty and error states.
- [x] Event create/edit/delete with client-side range validation.
- [x] Contacts view: collection selector, debounced search, empty and error states.
- [x] Contact create/edit/delete with field limits mirroring the server.
- [x] Korean and English strings; all interpolated values pass through `esc`.
- [x] `node --check` on `web/app.js` passes.
- [x] Architecture lint passes 27/27, including the capability DTO cross-check
      between server and web.

Implementation notes worth remembering:

- The web `capabilityDto` validator asserts an exact key set, so adding server
  capabilities without updating it would have failed the whole bootstrap. The
  architecture lint caught this, which is why it is a useful gate.
- `t()` has no fallback argument; PIM strings reuse existing keys where possible.
- The reviewed direct `db::open` ceiling moved from 416 to 423 for the PIM
  collection, object, change-journal and DAV credential reads.

## Phase B — full regression

- [x] Focused PIM unit and handler tests pass (4/4).
- [x] Optimized `cargo check --locked` passes.
- [x] Architecture lint passes 27/27.
- [x] Full Rust suite passes with zero failures (290 passed, 0 failed).
- [x] Migration path 54 → 61 verified on a disposable clone (Phase C).
- [x] Secret scan and synthetic-residue check clean (Phase E bundle).

## Phase C — candidate image and functional gates

- [x] Build the candidate image; record image ID and binary sha256.
      Image `shnas-rust:all-features-20260828-r145-pim-schema61`,
      id `sha256:376f3a44c64f9c9a6ce163ba897bbb1bff38dbee31a5cfb05c83eec914c43a30`,
      binary sha256 `c91ac471fb24bdc51aebbf80296b3c85c58f03899ed276c2947080bc432f2d43`.
- [x] schema54 → 61 migration twice on a disposable production clone; proved
      idempotency (both runs exit 0), `quick_check ok`, 7 → 7 users, all
      schema55–61 tables and indexes present, `pim` flag still disabled.
- [x] Staged health gate on the clone: `candidate_healthy`,
      `rollback_mode: database_restore`, stage DB schema 61, users preserved.
- [x] schema61 PIM E2E passes 31/31 (`schema61_pim_e2e.json`).
- [x] Feature-disabled E2E: PIM JSON API returns 403 and DAV refuses before
      the flag is enabled; `calendar`/`contacts` capabilities report false.
- [x] Re-run the schema55–61 E2E suites against this consolidated image.
      All five pass on image `...r145-pim-schema61`: comments/OIDC 17/17,
      full-text 19/19, LDAP 13/13, sync pairing 12/12, PIM 31/31 — 92 checks.
- [x] Independent client interoperability: 13/13 with two client stacks that
      were not written against shNAS — `caldav` 3.2.1 for CalDAV and
      `vdirsyncer` 0.20.0's CardDAV storage — behind an nginx front end, with
      `vobject` parsing every response body.

### The interop gate found a real bug that 31/31 hand-written checks missed

`REPORT` was rejected unless `Depth: 0` was sent. Real CalDAV clients address
collection reports with `Depth: 1`, so **every standard client would have failed
to sync calendars** even though the protocol gate passed. RFC 4791 §7.1 and RFC
6578 §3.2 place these reports on the collection itself and clients use 0 and 1
interchangeably; shNAS now accepts both and refuses only `infinity`.

Fixed in `rust/src/pimdav.rs` with regression test
`report_accepts_client_depth_zero_and_one_but_refuses_infinity`. The Rust suite
is now **291 passed, 0 failed**. The corrected image is
`shnas-rust:all-features-20260828-r145b-pim-depthfix`.

This is the argument for driving a real client against a protocol surface rather
than only the requests we thought to write.
- [x] Restart persistence verified for PIM objects, contacts, and DAV reads.

What the schema61 gate actually proves, beyond CRUD: 201-vs-204 PUT
signalling, `If-Match`/`If-None-Match`/`If-None-Match: *` preconditions,
conditional GET returning 304 with an empty body, 415 for the wrong media type
and 409 for an unparseable payload instead of a 500, `Depth: infinity`
rejection, DOCTYPE/entity rejection in REPORT bodies without leaking file
content, cross-kind report rejection, time-range selection *and* exclusion,
multiget 404 members, sync-token incrementality plus delete tombstones, and
cross-user denial on both the DAV and JSON surfaces.

## Phase D — performance parity

r144 exists because read/metadata performance is shNAS's strongest proven
advantage. The candidate must not trade that away for features.

- [x] Same-image control runs first, and the noise guard was respected rather
      than argued around.
- [x] warm 256 MiB GET c2, small GET RPS, PROPFIND RPS, durable PUT measured.
- [x] **Parity passes: 8/8 gates.** `performance-parity-longsample.json`.
- [x] Reject promotion on any unexplained regression in the read/metadata path —
      none found.

The first three attempts returned `inconclusive-noisy-host`, and the cause was a
defect in the measurement rather than the candidate. Each sample ran only
0.24–0.53 s, short enough that a neighbouring process waking up moved the result
more than any real effect; same-image control ratios swung 0.50–1.94.

The parity gate now accepts per-workload request counts
(`--small-get-requests`, `--propfind-requests`, `--large-get-requests`,
`--durable-put-requests`). With samples lengthened to 1.3–2.5 s the control
ratios tightened to 0.97–1.13 and the comparison resolved:

| Workload | Throughput ratio | p95 ratio | Gate |
| --- | --- | --- | --- |
| warm 256 MiB GET c2 | 0.991 | 0.998 | pass |
| small GET RPS c8 | 1.007 | 0.982 | pass |
| PROPFIND RPS c4 | 0.966 | 1.012 | pass |
| durable 1 MiB PUT | 1.039 | 0.984 | pass |

Policy is throughput ≥ 0.95 and p95 ≤ 1.10 of stable. All four workloads land
within 3.4% of r144, so seven feature layers were added without giving up the
read/metadata advantage r144 exists to protect. One control ratio still touched
1.133, so `control_noisy` remains true: these numbers are sound as a regression
check but should not be quoted as competitive benchmarks.

## Phase E — evidence and decision

- [x] Timestamped `.ops-backups` bundle with README and checksums.
- [x] Secret scan and residue check clean.
- [x] Rollback bundle: schema54 database plus r144 image identity, captured with
      the SQLite Backup API and verified by a full restore rehearsal.
- [x] Update master roadmap and handoff with the decision.
- [ ] Promote only after operator authorization; otherwise retain as candidate.

### Rollback rehearsal result

`scripts/rollback_rehearsal_gate.py` proves the disaster path rather than
assuming it, in four steps against a disposable clone:

1. Capture a consistent schema54 bundle from live production, read-only.
2. Migrate the clone forward with the candidate: schema 54 to 61, exit 0.
3. Confirm r144 **refuses** the migrated clone:
   `unsupported-schema-version:61; expected:54`, and does not mutate it.
4. Restore the bundle and boot r144 on it: `/api/health` reports `ok`,
   `quick_check ok`, 0 foreign-key issues, all 7 users preserved.

Production was re-read after the rehearsal and was unchanged at schema 54 with
7 users. Ran twice with identical results. The bundle is a single
self-contained file with a `MANIFEST.json` recording the ordered rollback
procedure, both image ids, and the database checksum; the gate deletes the
`-wal`/`-shm` sidecars its own verification read creates, because a stale
sidecar next to a restore bundle can silently shadow the bundle contents.

Bundle contents are git-ignored and mode 0600. Because the bundle is a copy of
the live user database, it must be treated as production data: keep it on the
host, never commit it, and re-capture at the actual promotion window rather than
relying on this rehearsal copy.

## Phase F — schema62 server-to-server federation (complete)

Federation was the last spec-defined, server-side-only gap in the earlier
competitive comparison, which is why it was chosen: it is verifiable between two
local instances without any external service. Design detail lives in
`docs/SHNAS_FEDERATION.md`.

- [x] Open Cloud Mesh discovery at `/.well-known/ocm` and legacy `/ocm-provider`.
- [x] Admin peer allowlist with independent inbound/outbound switches.
- [x] Outgoing shares, inbound `POST /ocm/shares`, and single-use invites.
- [x] Federated read data plane over `/ocm/dav/{providerId}` with per-share
      shared secrets accepted as Basic or Bearer.
- [x] schema62 migration adds four tables and inserts the `federation` flag
      **disabled**; two unit tests cover idempotency and DDL rollback.
- [x] `federation` capability wired through server and web in lockstep, which the
      capability DTO cross-check in the architecture lint enforces.
- [x] Two-instance E2E: **41/41 pass** on the final image.
- [x] Full Rust suite: **301 passed, 0 failed**.
- [x] Architecture lint 27/27, with the reviewed direct `db::open` ceiling moved
      from 423 to 431 and the reason recorded.
- [x] All schema55-61 suites re-run on the federation image: 105 checks pass.
- [x] Migration 54 to 62 on a disposable production clone: pass, `issues: []`,
      idempotent, 7 users preserved, `federation_flag_enabled: false`.
- [x] Staged release health: `candidate_healthy`, `promotion_allowed: true`,
      `rollback_mode: database_restore`.
- [x] Performance parity versus r144: **pass, 8/8**.
- [x] Rollback rehearsal at schema62: r144 refuses
      `unsupported-schema-version:62; expected:54`, bundle restore boots healthy.
- [x] `docs/SHNAS_FEDERATION.md` written.
- [ ] Promotion requires explicit operator authorization.

Candidate image: `shnas-rust:all-features-20260828-r146f-ocm-federation`
(`sha256:d0f98514136dd1343003012213de87ed4606fa8a7576bcce46766ea2789e537f`),
schema 62. Evidence:
`.ops-backups/20260828-r146-ocm-federation-candidate/` and
`.ops-backups/20260828-r146-rollback-rehearsal/`.

### Parity ratios at schema62 (candidate / r144, median)

| Workload | Throughput | p95 | Gate |
| --- | --- | --- | --- |
| warm 256 MiB GET c2 | 1.011 | 1.015 | pass |
| small GET RPS c8 | 1.009 | 0.958 | pass |
| PROPFIND RPS c4 | 0.981 | 1.007 | pass |
| durable 1 MiB PUT | 1.017 | 0.984 | pass |

Eight feature layers are now stacked on top of r144 and the read/metadata path is
still within 2% of it. `control_noisy` remains true on this shared host, so these
are regression evidence and not competitive benchmark numbers.

### Five real defects the two-instance gate found

Unit tests passed on all five. Driving two real servers against each other is
what surfaced them:

1. `list_peers` answered 200 while the feature flag was disabled, unlike the
   other eleven surfaces. That is an information leak on a disabled feature.
   All twelve surfaces now share one `require_feature` check.
2. The SSRF guard blocked private-range peers unconditionally, which would have
   made LAN and VPN federation impossible on exactly the networks a NAS lives on.
   Replaced with explicit env opt-ins; cloud metadata, link-local, multicast and
   non-loopback literals stay blocked even when the opt-ins are on.
3. `federation_error` collapsed distinct failures into one opaque code. Real
   codes are preserved now, and anything outside the federation vocabulary is
   treated as an internal fault: 500 out, full chain to the log.
4. Path traversal produced 500 instead of 400.
5. The evidence writer crashed on binary response details.

### A gate defect, not a product defect

`schema61_pim_e2e.py` asserted `after["schema"] == 61`, so it failed against a
consolidated schema62 image even though every PIM behaviour was correct. It now
takes `--expected-schema`, the same correction already applied to the schema59
and schema60 gates. Worth noting because the failure looked like a regression in
calendar storage and was not.

## Current queue

1. **DONE** — Phase A Calendar/Contacts UI.
2. **DONE** — Phase B full regression (301/301 Rust, lint 27/27).
3. **DONE** — Phase C: image, migration, staged health, all schema55–61 suites
   re-run on this image, and two independent CalDAV/CardDAV client stacks.
4. **DONE** — Phase D parity: pass, 8/8, after the sample-length fix.
5. **DONE** — rollback bundle and restore rehearsal, at schema61 and schema62.
6. **DONE** — Phase F schema62 OCM federation, gated on the r146f image.
7. **BLOCKED ON OPERATOR** — Phase E promotion. Nothing technical is
   outstanding; the candidate is held only for authorization.

### Verified gate results — final r146f image (2026-08-28)

| Gate | Evidence file | Result |
| --- | --- | --- |
| OCM federation two-instance E2E | `schema62-federation-e2e.json` | 41/41 pass |
| comments + OIDC E2E | `schema55-comments-oidc-e2e.json` | 17/17 pass |
| full-text search E2E | `schema58-fulltext-e2e.json` | 19/19 pass |
| LDAP E2E | `schema59-ldap-e2e.json` | 13/13 pass |
| sync pairing E2E | `schema60-sync-pairing-e2e.json` | 12/12 pass |
| schema61 PIM E2E | `schema61-pim-e2e.json` | 31/31 pass |
| third-party client interop | `schema61-pim-client-interop.json` | 13/13 pass |
| Migration preflight 54→62 | `migration-preflight.json` | pass, idempotent |
| Staged release gate | `staged-release.json` | candidate_healthy |
| Performance parity | `performance-parity.json` | pass, 8/8 gates |
| Architecture lint | `architecture-lint.json` | 27/27 |
| Rust suite | `rust-test-summary.txt` | 301 passed, 0 failed |
| Rollback rehearsal at schema62 | `rollback-rehearsal.json` | pass |

146 functional checks. Evidence:
`.ops-backups/20260828-r146-ocm-federation-candidate/` with `README.md` and
`SHA256SUMS.txt`, plus `.ops-backups/20260828-r146-rollback-rehearsal/`. The
earlier schema61 bundle `.ops-backups/20260828-r145b-pim-depthfix-candidate/` is
retained as the r145b lineage. Secret scan clean.
Production remained exact r144/schema54 throughout; every gate ran against a
disposable clone or a fresh temporary data root on a loopback-only port.

## Where this leaves the competitive position

Verified additions over production r144: comments and mentions, OIDC, scoped
sync tokens, document full-text search, LDAP/AD, secure desktop-sync pairing,
Calendar/Contacts with CalDAV/CardDAV that two independent clients can actually
use, and server-to-server federation over Open Cloud Mesh. That closes the
collaboration, enterprise-identity, search, groupware and federation gaps against
Nextcloud, oCIS, Seafile, SFTPGo and OxiCloud that the earlier comparison
identified as shNAS's clearest weaknesses, and it does so without regressing the
read/metadata path.

Still open, and none of it is closed by this candidate: a mature desktop sync
client with signed installers (the server-side pairing and token plumbing is
verified, the packaged GUI is not), multi-storage S3/Azure primary backends,
multi-node HA, mature iOS/Android apps, and the chat/video/wiki/app-ecosystem
breadth that keeps Nextcloud ahead on raw feature count. Federation is
read-only and proven shNAS-to-shNAS; no live Nextcloud or oCIS peering test has
been run.

### Test-harness corrections made while gating

Four failures during this pass were defects in the *gates*, not the product.
Recording them so the same time is not spent twice:

- `schema59_ldap_e2e.py` and `schema60_sync_pairing_e2e.py` asserted
  `schema == 59` / `== 60`. A consolidated image legitimately reports 61, so
  both now take `--expected-schema`.
- `schema61_pim_e2e.py` had the same hardcoded assertion at 61 and failed against
  the schema62 federation image. It now takes `--expected-schema` too.
- A mention aimed at a user who cannot see the commented file records **no**
  mention row at all; access is resolved at write time rather than filtered at
  read time. The gate now asserts that stronger behaviour.
- `/api/v2/oidc/callback` is a browser landing endpoint, so it reports failure
  by redirecting with an error code rather than returning a JSON API error.

## Honest competitive position

Even with all eight layers released, shNAS does not exceed Nextcloud in total
feature count. It has no chat, no video calls, no wiki, and no app ecosystem.
What this candidate does achieve is a defensible claim: for file-serving
performance, NAS-native operation, backup and recovery, and standards-based
access including federated sharing, shNAS becomes competitive with or better than
the comparators on the dimensions actually measured. Remaining structural gaps
are multi-storage backends, multi-node HA, mature mobile clients, and packaged
desktop sync installers.
