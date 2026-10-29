# shNAS master engineering roadmap

> 현재 계획은 [SHNAS_PLAN_2026-11.md](SHNAS_PLAN_2026-11.md)를 따른다. 이 문서는 이전 로드맵 기록이다.

Last updated: 2026-08-28

This is the single execution index for shNAS. Detailed rationale remains in SHNAS_COMPETITIVE_PERFORMANCE_STRATEGY.md, implementation ordering remains in SHNAS_SOFTWARE_OPTIMIZATION_ROADMAP.md, and release evidence lives under .ops-backups.

## North star

shNAS is not optimized for one benchmark number. Promotion requires a candidate to improve or preserve the complete product envelope:

1. single-user responsiveness and throughput;
2. concurrent-user throughput and latency;
3. p95 and p99 slow-tail behavior;
4. crash-safe durable acknowledgement and atomic publication;
5. authentication, authorization, path and symlink containment, and secret safety;
6. quota, lock, and race correctness;
7. HTTP, WebDAV, Samba, and POSIX namespace and validator semantics;
8. backup, restore, migration, and rollback recoverability;
9. operational simplicity and evidence-backed rollback.

Competitive superiority may only be claimed on dimensions that are normalized and measured. Logical bytes, physical new bytes, page-cache effects, compression or deduplication, durable acknowledgement, and client concurrency must be reported separately.

## Current production baseline

- Rust: exact r146i conditional-read release, inheriting the r144 ETag consistency work and r139 large-PUT admission/durability behavior.
- Nginx: r144 ETag gateway retaining the r136 upstream keepalive transport.
- Production image: shnas-rust:all-features-20260828-r147-basic-ops-perf, schema 62.
- Authenticated reads are served by front-end `sendfile` again. r147 granted the nginx worker the traversal it was missing (opc group membership, `o+x` on `/home/ubuntu`, `g+rx` on `data/`) and re-enabled the four `NAS_HTTP_OFFLOAD_*` switches. Measured on production: 3,430 MiB/s median for a 256 MiB authenticated download, against 117.7 MiB/s while offload was disabled. The application still probes readability per request and streams the bytes itself if the probe fails.
- Basic file operations were the r147 focus: 512 KiB stream and upload buffers, delta directory-catalog refresh instead of a full rewrite every 3 s, one fsync per mutation instead of three, and no staging directory for single-file copies. Application-path download improved 3.25x and two-stream throughput 3.60x; large-directory listing and every write-side stage went from not completing to completing.
- Persistent filesystem: ext4 on the single /dev/sda1 Oracle BlockVolume.
- Durable high-entropy unique-write ceiling: about 93-94 MiB/s on the current device.
- Production stays at r147 until a later candidate passes all gates and rollback evidence exists. Rollback to r146j is image-only (same schema 62); the pre-deploy database copy is at `.ops-backups/20260829-r147-basic-ops-perf/pre-deploy-schema62.db`. Past schema 54, image-only rollback to r144 or earlier is invalid: restore a schema54 bundle first.

## Completed program

| Release | Scope | Decision or result | Canonical evidence |
| --- | --- | --- | --- |
| r130-r136 | control path, GET offload, auth, cache, keepalive | promoted only evidence-backed improvements | see strategy and handoff |
| r137 | sub-1MiB zero-growth PUT fast path | promoted after boundary, auth, quota, lock, crash gates | see strategy and handoff |
| r138 | large transfer investigation | established device-limited durable PUT and found the pre-existing GET versus PUT ETag mismatch | .ops-backups/20260826-215850-r138-large-transfer-baseline and .ops-backups/20260826-232346-r138-large-transfer-hypothesis |
| r139 | large PUT admission and physical-space safety | historical production; retained rollback lineage | .ops-backups/20260827-001640-r139-large-put-admission |
| r140 | mixed GET plus PUT plus PROPFIND concurrency | no new production performance patch justified | see strategy and handoff |
| r141 | cold-path validation | no new production performance patch justified | see strategy and handoff |
| r142 | contemporaneous competitor matrix | comparison proof complete; OxiCloud PUT later required physical-byte normalization | .ops-backups/20260827-072831-r142-contemporary-competitor-proof |
| r143 | OxiCloud fairness and upload device ceiling | no upload-algorithm patch; fair unique-data shNAS 93.95 versus OxiCloud median 88.11 MiB/s; device ceiling about 94 MiB/s | .ops-backups/20260827-120607-r143-upload-ceiling-oxicloud-fairness |
| r144 | strong ETag consistency across PUT/GET/PROPFIND and conditional reads | promoted; ordinary X-Accel/sendfile retained, exact strong validator unified | .ops-backups/20260827-133440-r144-etag-consistency |
| r145 | transparent storage discovery + disposable Btrfs validation | no production change; Btrfs normal zstd semantics/allocation PASS, storage-capability claim corrected, home-only dedupe hardened; evidence-only candidate retained | `.ops-backups/20260827-143545-r145-storage-architecture-discovery`, `.ops-backups/20260827-184416-r145-disposable-btrfs-validation` |
| r146 | storage-performance preflight + noisy-host parity controls | no production change; no spare test BlockVolume; ext4 mkfs blocked at destructive guard; r145 candidate current-ext4 parity PASS after same-image/port-swap/single-path controls | `.ops-backups/20260827-211736-r146-storage-performance-preflight` |
| r147 | destructive-guard hardening + ext4 discard harness | user approval obtained but host blocked challenge-approval route; no mkfs/mount; added read-only live-device guard + already-mounted ext4 A/B benchmark; architecture lint 22/22 | `.ops-backups/20260827-220214-r147-ext4-discard-policy` |
| r148 | OCI BlockVolume automation preflight | IMDS + instance-principal signer OK; BlockStorage list and Compute attachment list denied 404 by IAM; no OCI config/env credentials; no cloud resource created | `.ops-backups/20260827-221709-r148-oci-blockvolume-preflight` |
| source schema55-60 + native desktop manager | comments/mentions, OIDC, desktop sync credentials/secure pairing/GUI, document full-text search, LDAP/AD | source-only; server 284/284, CLI 15/15, desktop 7/7, architecture lint 27/27, secure-pairing E2E 12/12, production-clone migration/staged health PASS; exact-r144 parity remains noisy/inconclusive; local ARM64 Debian package smoke PASS; no production change | `docs/SHNAS_FILE_COMMENTS.md`, `docs/SHNAS_OIDC.md`, `docs/SHNAS_DESKTOP_SYNC.md`, `docs/SHNAS_SYNC_DESKTOP_APP.md`, `docs/SHNAS_FULLTEXT_SEARCH.md`, `docs/SHNAS_LDAP.md`, `.ops-backups/20260828-sync-desktop-candidate` |
| r145b (schema61) | Calendar/Contacts + CalDAV/CardDAV consolidated onto schema55-60 | candidate; 105 checks, Rust 291/291, parity 8/8, migration/staged health/rollback rehearsal PASS; superseded by r146; no production change | `.ops-backups/20260828-r145b-pim-depthfix-candidate`, `.ops-backups/20260828-r145b-rollback-rehearsal` |
| r146 (schema62) | server-to-server federation over Open Cloud Mesh, consolidated onto schema55-61 | candidate; 146 checks, Rust 301/301, lint 27/27, parity 8/8, migration 54→62, staged health, schema62 rollback rehearsal all PASS; superseded by r146i; no production change | `docs/SHNAS_FEDERATION.md`, `.ops-backups/20260828-r146-ocm-federation-candidate`, `.ops-backups/20260828-r146-rollback-rehearsal` |
| r146i (schema62) | X-Accel offload correctness + broad product regression + UI refinement + dragonball removal + openssl CVE | candidate; found and fixed a live production 403 on every authenticated file read; Rust 307/307, product regression 68/68, lint 27/27, security 11/11, CVE pass, parity 8/8, migration 54→62, staged health, rollback rehearsal all PASS; awaiting operator authorization; no production change | `.ops-backups/20260828-r146-promotion`, `.ops-backups/20260828-r146i-rollback-rehearsal` |

## Current source-only product candidate: schema60 plus native desktop manager

The combined source candidate addresses five material competitive gaps without changing production: file comments/mentions, OIDC login/linking, desktop folder synchronization, asynchronous document full-text search, and LDAP/Active Directory login plus stable account mapping. Schema60 adds browser-approved, OS-vault-backed secure pairing on top of the scoped token model. The native manager adds multi-folder GUI/tray scheduling, pause/resume, explicit login startup, status/error UX, and atomic GUI+CLI packages without storing bearer credentials in its configuration. LDAP still permits only certificate-verified LDAPS or StartTLS, maps a stable provider subject, and never persists directory passwords.

This is not an r145+ production claim. Exact production is r146i/schema62 since 2026-08-28, ext4, single node. The exact schema60 server candidate passed 284/284 optimized Rust tests, secure-pairing E2E 12/12, production-clone migration/staged health, and the earlier LDAP/combined gates. The desktop layer separately passed CLI 15/15, manager 7/7, Windows cross-check, and extracted ARM64 Debian GUI launch. GitHub-native WiX/DMG jobs, signing/notarization, Apple Silicon packaging, and auto-update remain open. Server data-plane parity remains `inconclusive-noisy-host`; no favorable subset is claimed. Promotion still requires clean-host parity, schema54 backup/restore rehearsal, writer quiescence, final evidence revalidation, and explicit operator authorization. See `docs/SHNAS_SYNC_DESKTOP_APP.md` and `.ops-backups/20260828-sync-desktop-candidate`.

## Open production defect: X-Accel offload returns 403 for every file read

Found by the new r146 product regression gate. **Production is not serving
authenticated file bytes at all**, and has not since 24 Aug. This is a live r144
defect, not a candidate regression.

shNAS answers ordinary reads with `X-Accel-Redirect`; nginx then opens the file
as `www-data` (uid 33) while the data tree is `opc:opc` mode 0700, so nginx fails
with `Permission denied` and returns 403. The application cannot observe this
because it has already delegated the response. Live logs show 60 thumbnail, 13
preview, 1 document, 1 list and 21 WebDAV GET 403s with no successful file-byte
response after 24 Aug.

Earlier gates all tested the bare application, which returns the redirect header
and looks correct. Putting nginx in front is what exposed it.

Fixed in r146i: shNAS probes the front-end identity before offloading, falls back
to application streaming when the front end cannot read the file, and now answers
`If-None-Match` on the streamed path so conditional GET is preserved. Deployment
must set `NAS_HTTP_OFFLOAD_UID`/`NAS_HTTP_OFFLOAD_GIDS`; the better long-term fix
is making the data tree group-readable by the nginx worker so the sendfile fast
path is restored rather than bypassed.

## Active candidate track: r146i (all gates passed, awaiting authorization)

r146i supersedes r146f. It carries all eight source-only layers (schema 55
through 62: comments/mentions, OIDC, scoped sync tokens, document full-text
search, LDAP/AD, secure sync pairing, Calendar/Contacts with CalDAV/CardDAV, and
server-to-server federation over Open Cloud Mesh), plus the X-Accel offload fix,
the openssl 3.5.8-r0 CVE upgrade, the r146 UI refinement pass and complete
removal of the dragonball theme. The canonical execution checklist stays
`docs/history/SHNAS_R145_CANDIDATE_PLAN.md`; federation design is in
`docs/SHNAS_FEDERATION.md`.

Candidate image: `shnas-rust:all-features-20260828-r146i-conditional`
(`sha256:f49a211193d6064c3354879cdc7d6f845fd82a684c28e80249d3100c9a4beda5`),
schema 62. Gates on this exact image: Rust 307/307, product regression 68/68,
lint 27/27, security regression 11/11, CVE pass, migration 54→62 `issues: []`,
staged `promotion_allowed: true`, parity 8/8, compatibility pass, rollback
rehearsal pass. Evidence: `.ops-backups/20260828-r146-promotion` and
`.ops-backups/20260828-r146i-rollback-rehearsal`.

**Every gate passes** and the candidate is technically promotable, but it has not
been promoted: production remains exact r144/schema54/ext4 with all eight new
feature flags defaulting to disabled.

| Gate | Result |
| --- | --- |
| OCM federation two-instance E2E | 41/41 |
| Comments + mentions + OIDC E2E | 17/17 |
| Document full-text search E2E | 19/19 |
| LDAP / Active Directory E2E | 13/13 |
| Secure desktop sync pairing E2E | 12/12 |
| CalDAV/CardDAV protocol E2E | 31/31 |
| Third-party DAV client interop | 13/13 |
| Migration schema 54 to 62 | pass, idempotent, 7 users preserved |
| Staged release health | candidate_healthy, promotion_allowed |
| Performance parity versus r144 | pass, 8/8 |
| Rollback rehearsal at schema62 | pass |

146 functional checks, Rust suite 301 passed / 0 failed, architecture lint 27/27.
Parity medians against r144: warm large GET 1.011, small GET 1.009, PROPFIND
0.981, durable PUT 1.017, all p95 within 1.015. `control_noisy` is still true on
this shared host, so these ratios are valid as a regression check only and are
not quotable as competitive benchmark numbers.

Federation is allowlist-only: an administrator registers a peer domain, with
independent inbound and outbound switches, before any share moves in either
direction. The data plane is read-only, confined to the shared subtree, and
authenticates each request with a per-share secret over Basic or Bearer. Outbound
peer connections are restricted to globally routable HTTPS by default; private
and plaintext peers require explicit env opt-ins, and cloud metadata,
link-local, multicast and non-loopback literals stay blocked regardless.

Two of the five defects the two-instance gate found are worth recording. First,
`list_peers` answered 200 while the feature flag was disabled, unlike the other
eleven surfaces, which is an information leak on a disabled feature. Second, the
SSRF guard blocked private-range peers unconditionally, which would have made
federation unusable on the LAN and VPN networks a NAS actually lives on. Neither
was visible to unit tests; both required running two real servers against each
other.

Rollback posture is proven at schema62 as well: r144 refuses a migrated database
with `unsupported-schema-version:62; expected:54`, and the captured schema54
bundle plus `scripts/rollback_rehearsal_gate.py` demonstrate the supported path.
Evidence: `.ops-backups/20260828-r146-ocm-federation-candidate` and
`.ops-backups/20260828-r146-rollback-rehearsal`.

Remaining before promotion: writer quiescence, a fresh bundle capture at the
promotion window, and explicit operator authorization. Structural gaps this
candidate does not close: packaged desktop GUI sync clients with signed updates,
multi-storage S3/Azure primary backends, multi-node HA, mature iOS/Android apps,
and the chat/video/wiki/app-ecosystem breadth where Nextcloud still leads on raw
feature count. Federation itself is read-only and proven shNAS-to-shNAS only.
## Superseded candidate track: r145b (all gates passed, awaiting authorization)

All accumulated source-only work (schema 55 through 61: comments/mentions, OIDC,
scoped sync tokens, document full-text search, LDAP/AD, secure sync pairing, and
Calendar/Contacts with CalDAV/CardDAV) is consolidated into one release
candidate. The canonical execution checklist is
`docs/history/SHNAS_R145_CANDIDATE_PLAN.md`.

Candidate image: `shnas-rust:all-features-20260828-r145b-pim-depthfix`
(`sha256:cd191259972c0db69b60863d8515af1af81474d54c767d4e41b1a55cd522941a`),
schema 61, migration base 46. **Every gate now passes** and the candidate is
technically promotable, but it has not been promoted: production remains exact
r144/schema54/ext4 with all seven new feature flags defaulting to disabled.

| Gate | Result |
| --- | --- |
| Comments + mentions + OIDC E2E | 17/17 |
| Document full-text search E2E | 19/19 |
| LDAP / Active Directory E2E | 13/13 |
| Secure desktop sync pairing E2E | 12/12 |
| CalDAV/CardDAV protocol E2E | 31/31 |
| Third-party DAV client interop | 13/13 |
| Migration schema 54 to 61 | pass, idempotent, 7 users preserved |
| Staged release health | candidate_healthy, promotion_allowed |
| Performance parity versus r144 | pass, 8/8 |
| Rollback bundle + restore rehearsal | pass |

105 functional checks, Rust suite 291 passed / 0 failed, architecture lint 27/27.
Parity ratios against r144: warm large GET 0.991, small GET 1.007, PROPFIND
0.966, durable PUT 1.039, all p95 within 1.012. `control_noisy` is still true on
this shared host, so these ratios are valid as a regression check only and are
not quotable as competitive benchmark numbers.

Interoperability verification found a real protocol defect that hand-written
checks had missed: `REPORT` was rejected unless the client sent `Depth: 0`,
while Thunderbird, Evolution and the `caldav` library address collection
reports with `Depth: 1`. Calendar sync would have failed from every standard
client. Fixed in `rust/src/pimdav.rs` with a regression test that accepts 0 and
1 and still refuses `infinity`.

Rollback posture is now proven rather than assumed. The stable r144 image
refuses a migrated database with `unsupported-schema-version:61; expected:54`,
so image-only rollback stops being valid the moment production migrates. The
captured schema54 bundle plus `scripts/rollback_rehearsal_gate.py` demonstrate
the supported path: restore the schema54 database, then redeploy r144, which
boots healthy with all 7 users intact. Evidence:
`.ops-backups/20260828-r145b-rollback-rehearsal` and
`.ops-backups/20260828-r145b-pim-depthfix-candidate`.

Remaining before promotion: writer quiescence, a fresh bundle capture at the
promotion window, and explicit operator authorization. Structural gaps this
candidate does not close: mature desktop GUI sync clients with signed updates,
multi-storage S3/Azure primary backends, multi-node HA, server-to-server
federation, mature iOS/Android apps, and the chat/video/wiki/app-ecosystem
breadth where Nextcloud still leads on raw feature count.

## Completed production release: r144 strong ETag consistency

Problem: X-Accel static serving replaces the Rust nanosecond and ctime strong ETag with the weaker Nginx second-mtime and size ETag. The GET validator therefore cannot be reused reliably for PUT If-Match. Historical proof returns 412.

Candidate principles:

- keep the stronger Rust ETag instead of downgrading it;
- ordinary GET, HEAD, and ordinary Range remain on X-Accel and sendfile;
- WebDAV X-Accel uses a dedicated internal location that exposes the upstream strong ETag without generating a competing static ETag;
- requests requiring ETag evaluation are decided by Rust;
- validator-dependent body reads use an O_NOFOLLOW pinned file descriptor and recheck device, inode, size, mtime, ctime, and mode before streaming;
- matching If-None-Match returns 304 before opening the body;
- preserve validator precedence, Range and If-Range, MIME, Last-Modified, HEAD, and security headers.

Release gates (all complete):

- optimized compile and full Rust tests;
- architecture lint;
- synthetic PUT to GET to PROPFIND validator equality;
- GET ETag to conditional PUT round trip;
- strong and weak validator behavior and HTTP date precedence;
- Range, If-Range, and HEAD;
- external same-size plus restored-mtime POSIX mutation invalidates the old ETag through ctime;
- auth, disabled user, quota, LOCK and UNLOCK, symlink rejection, and leak cleanup;
- crash and durability 9 of 9;
- migration preflight and staged health plus rollback proof;
- ordinary-read performance parity, with validator direct-path cost reported separately.

Canonical evidence: .ops-backups/20260827-133440-r144-etag-consistency.

## Next performance architecture: transparent storage

r143 proves another WebDAV write loop cannot make durable high-entropy writes several times faster on the current single device. The next candidate must reduce physical bytes or increase physical device throughput without breaking the existing file contract.

### Preferred first spike: filesystem-transparent Btrfs

The current kernel and host tools support Btrfs, reflink, and the Linux dedupe ioctl. An isolated Btrfs candidate should measure:

- transparent zstd compression on compressible versus high-entropy data;
- reflink clone behavior and CoW correctness;
- duplicate-extent sharing of independently written identical data;
- physical allocation before and after dedupe;
- crash, scrub, and recovery semantics;
- normal POSIX visibility to Nginx, a Samba-style reader and writer, and a shNAS worker;
- xattr, ACL, mtime, ctime, and inode behavior used by ETag, catalog, and backup logic.

A loopback image on the current BlockVolume is valid for semantics and allocation ratios only, not an absolute storage-speed claim. Production-grade throughput A/B requires a dedicated or new BlockVolume.

### Custom CAS only if filesystem transparency is insufficient

Classification of the 197 raw-root/path matches found **106 production dependencies and 91 test-only references** across Rust services, Nginx, Samba-facing paths, lifecycle/recovery, snapshots/backups, catalog/watchers, media, upload/vault and operational paths. A WebDAV-only userspace CAS would therefore break existing contracts. A custom CAS requires a system-wide namespace abstraction or a filesystem-style presentation layer.

Security gates for any dedupe design include cross-user dedupe leakage and hash oracles, encrypted or vault data, refcount races, quota accounting, secure deletion expectations, symlink and path escape, manifest or object crash reconciliation, and backup or restore integrity.

## Competitive scorecard

For every serious comparator record shNAS, competitor, evidence, and semantic caveat for:

- 4 KiB and 1 MiB latency at c1 and c8 with p50, p95, and p99;
- 256 MiB and multi-GiB transfer with logical throughput and actual new physical bytes;
- compressible, duplicate, and high-entropy unique datasets separately;
- mixed GET plus PUT plus PROPFIND concurrency;
- cold and warm reads separately;
- durable acknowledgement and crash recovery when independently provable;
- conditional requests, Range, ETag, LOCK, quota, and namespace correctness;
- auth isolation, disabled-user behavior, traversal and symlink defenses, and secret handling;
- migration, rollback, and operational recovery.

## Mandatory release workflow

1. Document goal, hypothesis, success and failure thresholds, and rollback before production change.
2. Preserve before-state in a timestamped evidence bundle.
3. Implement in an isolated candidate tree and image.
4. Preserve rejected approaches and their failure reason.
5. Run correctness, security, and durability gates before interpreting performance.
6. Benchmark stable versus candidate with normalized data and tail latency.
7. Run migration and staged health plus rollback proof.
8. Only then snapshot rollback state and promote production.
9. Verify production health, DAV behavior, source hashes, and image identity.
10. Finalize README, VERIFY, checksums, secret scan, synthetic-residue check, and update this roadmap, handoff, and strategy.

## Current next actions

0. **Fix the live 403 first.** Production is not serving authenticated file bytes: nginx cannot read the 0700 `opc` data tree as `www-data`, so every download, preview, thumbnail and WebDAV GET returns 403 and has since 24 Aug. r146i contains the fix. This outranks the federation rollout because the current product is degraded in a way no user-facing gate previously covered.

1. **Decision point.** The r146i candidate `shnas-rust:all-features-20260828-r146i-conditional` (schema 62) has passed every technical gate: Rust 307/307, product regression 68/68, lint 27/27, security regression 11/11, CVE pass, migration 54→62, staged health, parity 8/8, compatibility pass, and a schema62 rollback rehearsal. It is held only for operator authorization. Promotion requires writer quiescence and a fresh schema54 bundle captured at the promotion window, because image-only rollback is invalid once the database migrates. Set `NAS_HTTP_OFFLOAD_UID`/`NAS_HTTP_OFFLOAD_GIDS` at deploy time, or make the data tree group-readable by the nginx worker to keep the sendfile fast path.
2. Keep exact r144 production and retain the r139/r136 rollback bundle and image lineage. r145 candidate `sha256:0f36a558cbbc85bc04a25cf6eeb161b5d14d36ba34ffebaf05d544e03a3a5adc` remains evidence-only, not deployed.
3. r147 storage-test safety tooling is ready. r148 confirms the next blocker: OCI instance-principal authentication works but BlockStorage/Compute authorization is denied, with no alternate OCI config/env credential path. Evidence: `.ops-backups/20260827-221709-r148-oci-blockvolume-preflight`.
4. Grant the instance dynamic group least-privilege access in the target compartment: `manage volumes`, `manage volume-attachments`, and `use instances`. Re-run read-only listing first; do not create a test volume until that succeeds.
5. After access is fixed, create a clearly named temporary BlockVolume, attach it, prove it is not the live `/dev/sda*` disk with `scripts/storage_test_target_guard.py`, and run the fair ext4-versus-Btrfs-zstd direct-device matrix. Remove the temporary cloud resource after evidence closure.
6. Keep the separate ext4 synchronous-discard versus periodic-trim A/B pending a runtime that can complete the platform-native destructive confirmation. r147 made the target guard and benchmark ready; no actual A/B result exists yet.
7. Require same-image/same-port controls for noisy-host small-request benchmarks; keep checksum detection distinct from repair and keep shared dedupe fail-closed.
8. Remaining structural gaps after r146, in rough order of competitive value: packaged and signed desktop sync installers, S3/Azure multi-storage primary backends, multi-node HA, mature iOS/Android apps. Federated **write** support and live Nextcloud/oCIS peering interop are the natural follow-ups to r146.

## 2026-08-28 schema60 secure sync-pairing source candidate

Schema60 supersedes schema59 as the latest source-only product candidate. Browser approval, client-secret binding, inactive-until-ACK token delivery, OS credential-vault storage, idempotent ACK, and self-revoking unpair are implemented for the official home-sync CLI. Exact image `sha256:57ab3f1f0a21281be37c3ab5967d3ba306fdaae7fd33d10f323c73a7d4f588ee` passed optimized Rust 284/284, client 15/15, architecture lint 26/26, pairing E2E 12/12, combined regression 19/19, schema54→60 clone migration twice, and staged health.

This improves secure onboarding but does not complete the mature desktop-product gap: native GUI/tray/installers, signed updates, selective-sync UI, and broad platform compatibility remain. Exact-r144 parity on this host was `inconclusive-noisy-host`; warm-large GET missed the gate while same-image controls were unstable. The immediate product gate is a clean-host parity rerun, not promotion. Production remains exact r144/schema54/ext4.

Evidence: `.ops-backups/20260828-schema60-sync-pairing-candidate`. Detailed boundary: `docs/SHNAS_SYNC_PAIRING.md`.
