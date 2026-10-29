# Namespace relocation contract (STOR03)

This implementation provides a staged namespace copy, a kernel write-barrier
gate, authenticated content verification, and a durable namespace-root switch.
It preserves the original tree. It does **not** establish the full STOR03
cross-pool acceptance goal: cross-filesystem encryption equivalence, shared
SMB remapping, ZFS execution, power-loss recovery on changed mounts, and native
kernel acceptance for a successful relocation still require the evidence
described below. The recorded Oracle Btrfs kernel does not deny writes through
an already-open FD after `ro=true`; cutover is unavailable on that kernel.
Its actual refusal and explicit-cancellation path have been verified.

## Availability and current limits

| Requirement | Implemented behavior |
| --- | --- |
| Source and destination | Existing dedicated Btrfs subvolumes or ZFS datasets; exact filesystem/pool and native identities are configured by host root. |
| Filesystem boundary | The initial adapter requires the same Btrfs filesystem UUID or ZFS pool GUID. Different filesystems/pools are rejected with `namespace-move-cross-filesystem-encryption-unverified`. |
| Source owner | Namespace-root inode UID must be 0. Existing group/ACL access may remain; the engine does not chown a live source to satisfy this rule. |
| Destination | Empty native root beneath a dedicated root-owned `0700` container. The container has exactly that one child. |
| Namespaces | `home:<id>` and `team:<id>` with current authorization. `shared` is rejected until the fixed Samba export can be remapped safely. |
| Existing native quota | Btrfs qgroup limits/parentage or ZFS quota and security properties must match. The engine never replaces native enforcement with the application's display estimate. |
| Mount security | `nosuid`, `nodev`, `noexec`, `nosymfollow`, explicit ACL options, and mounted security-label restrictions must match. They are part of native mount identity; readonly transitions are checked separately. |
| Existing writers | Application admissions must drain, then the native source must deny both an already open write FD and an already writable, dirty `MAP_SHARED` page. Failed proof prevents publication. |
| Other exports | Root policy must explicitly declare `external_exports: "none"`. This is a root assertion; complete dynamic discovery of third-party exports is not implemented. ZFS `sharenfs` and `sharesmb` must additionally be `off`. |
| Original data | Never deleted. After successful publication it remains native read-only. |
| Recovery | Every phase and job fence is durable. A failed/interrupted stage needs another action-specific approval. The engine does not retry a privileged action automatically. |
| Verification status | A ready target observation is a metadata preflight. It does not mean content hashes, existing-writer denial, or end-to-end relocation have passed. |

Native storage operation policies are documented in [NATIVE_STORAGE.md](NATIVE_STORAGE.md).
Those policies also provide the namespace lock used by this worker. A native
snapshot, quota mutation, receive, and namespace relocation cannot concurrently
mutate the same registered namespace through these workers.

## Root-owned policy

`NAS_NAMESPACE_MOVE_POLICY` defaults to `/etc/shnas/namespace-moves.json`. Its
protection rules are the same as the native-storage policy: root ownership,
regular file, one link, mode `0600`, protected ancestors, no symlinks, and
bounded size. The whole file's SHA-256 and exact binding are checked when the
job starts, during work, and at privileged boundaries. Editing an unrelated
binding also invalidates an already reviewed action; obtain a new review.

Example shape for **already provisioned** disposable Btrfs roots:

```json
{
  "v": 1,
  "bindings": [
    {
      "namespace": "home:alice",
      "target_id": "replacement-root",
      "generation": 1,
      "source": {
        "path": "/srv/shnas/data/homes/alice",
        "backend": "btrfs",
        "dataset": null,
        "native_id": "256:SOURCE-SUBVOLUME-UUID",
        "filesystem_id": "FILESYSTEM-UUID"
      },
      "target": {
        "path": "/srv/shnas/data/relocation-alice/data",
        "backend": "btrfs",
        "dataset": null,
        "native_id": "257:DESTINATION-SUBVOLUME-UUID",
        "filesystem_id": "FILESYSTEM-UUID"
      },
      "external_exports": "none",
      "max_bytes": 1099511627776,
      "max_entries": 100000,
      "retention_seconds": 2592000,
      "deadline_seconds": 3600
    }
  ]
}
```

The IDs above are placeholders, not usable authority. Obtain identities with
`shnas storage-native inspect /exact/host/path`. For ZFS, include the exact
dataset name and its native GUID. Host paths are constrained beneath
`NAS_ROOT`; the application persists the relative root so the application
and host worker may use their respective configured root prefixes.

The source, target container, other targets, and other namespaces must be
disjoint. A target container may not contain unrelated data. Nested native
subvolumes/datasets are rejected instead of silently omitting their contents.
The source/root policy is never inferred from a client-supplied path.

Host commands:

```sh
shnas namespace-move validate-policy
shnas namespace-move observe
shnas namespace-move work-once
shnas namespace-move worker
shnas namespace-move refresh-locations
```

`validate-policy` does not touch native properties and explicitly reports
`filesystem_verified: false`. `observe` performs a bounded metadata inventory,
native property inspection, and free-space estimate; it writes an observation
to the database without modifying the filesystem. Initial admission requires
an observation at most 300 seconds old. Space is estimated and **not reserved**.

The root worker is separate from ordinary application workers. Idle workers
use durable job notifications and a bounded fallback poll, not repeated full
tree scans. Native commands use the bounded fixed-argument runner. File-copy
deadlines are cooperative between filesystem calls; an uninterruptible kernel
I/O call is not a proven hard wall-clock deadline.

## API and approvals

All endpoints require a current administrator with current access to the
requested namespace. Mutating endpoints require CSRF protection. The worker
rechecks the current session, user state, session epoch, factor configuration,
administrator role, namespace access, root policy, job lease, and move lease.

| Endpoint | Contract |
| --- | --- |
| `GET /api/v2/admin/storage/moves?scope=home` | Current location, targets, durable moves, and explicit preflight state. |
| `POST /api/v2/admin/storage/moves/prepare` | Closed operation DTO to an immutable review object and SHA-256 target. |
| `POST /api/v2/admin/storage/moves/jobs` | `{ "v": 1, "prepared": ..., "step_up_token": ... }`; consumes approval and enqueues atomically. |
| `GET /api/v2/admin/storage/moves/jobs/{id-or-target-hash}` | Current submitter's job and durable move state. A lost POST acknowledgement is resolved by GET. |

Initial copy request:

```json
{"v":1,"scope":"home","operation":"copy","target_id":"replacement-root"}
```

Follow-up or recovery request:

```json
{"v":1,"scope":"home","operation":"quiesce","move_id":"CANONICAL-UUID"}
```

Valid operations are `copy`, `quiesce`, `commit`, `activate`, and `cancel`.
Follow-up requests use `move_id` and cannot change a target. Raw paths,
arbitrary options, mixed target/move identifiers, and unknown JSON keys are
rejected. Existing records are reviewed using their durable original contract;
their recovery does not require an empty-target preflight to pass again.

The prepare response has `purpose: "native-storage"`, a 64-character lowercase
hexadecimal target, and the complete `prepared` object. Use the existing
step-up flow with that purpose and target. The grant is bound to the exact
action, namespace, submitter, policy generation, source generation, move phase,
and verification evidence. It is consumed in the same transaction that creates
the durable job. A reviewed copy cannot authorize a later freeze, commit,
cancellation, or a changed target.

A long copy/verification may outlive the approval that admitted it while
continuously rechecking the current principal and job lease. Crossing the
source-freeze or namespace-publication boundary requires a still-valid approval.
If an expensive validation exceeds that lifetime, the operation fails safely
and needs another review; large-tree boundary latency remains an acceptance
item. Queued privileged jobs have one attempt, with no automatic resubmission.

## Execution and interruption behavior

| Stage | Durable behavior | Effect of interruption |
| --- | --- | --- |
| `copy` | Inventories source metadata; copies into the private target using per-entry checkpoints; reports `copied` with `hash_verified: false`. | Original remains available. A fresh copy action can resume after rechecking source fingerprints and target content. |
| `quiesce` admission | Requires no active upload, prepared publication/mutation, or pending sync replacement. Installs the namespace writer barrier atomically. | New durable writer admissions are rejected. The barrier survives worker death. |
| Native freeze | Creates an unnamed disposable inode and existing FD/mmap probe, records signed intent, sets source read-only, and verifies actual write denial. | Failed denial leaves the source read-only and application barrier installed. Only a newly approved cancellation can thaw this owned freeze. |
| Final verification | Reconciles the frozen source into the private target, hashes every source and target file, compares names/metadata/link topology, and signs the completed manifest. | Incomplete batches remain `pending`/`verifying`; they cannot authorize publication. |
| `commit` | Rechecks signed proof, native identities, metadata fingerprints, quota/security properties, writer barrier, and current authority; publishes a generation-incremented `activating` mapping in one transaction. | Namespace reads/writes fail closed while activating. The engine does not revert to the old path. |
| Activation | Makes the target container traversable, marks mapping active, clears exactly this barrier, records retention, and queues catalogue reconciliation. | A newly approved `activate` may complete only if its preserved verification and native identity checks still pass. |
| `cancel` before publication | Preserves the original and private staged copy; restores source writeability only for this move's authenticated freeze; removes its barrier. | Can be reviewed again. It never deletes or publishes the staged target. |

After `committed`, cancellation is rejected. Automatic rollback would risk
discarding writes made to the new root; it is deliberately unavailable. A new
move in the opposite direction would need its own valid target, policy,
verification, and approval.

Source retention is at least the configured duration, and this implementation
does not automatically purge a retained source after the timestamp. Existing
namespace deletion APIs are blocked for an outstanding or committed move until
a separately implemented retention-aware purge can account for both locations.
A cancelled move leaves its non-empty target private; it is not silently reused
or erased by a subsequent fresh admission.

## Application path and observation boundaries

The production router registers the four administrator endpoints above, and
the main binary dispatches the `namespace-move` command. The administrator
web page loads the relocation module through the versioned asset list also
used by the service worker. Browser rendering and real native execution remain
separate acceptance checks.

| Existing operation | Relocation behavior |
| --- | --- |
| Namespace reads and backup source selection | Resolve the signed current root. Backup source-owner eligibility retains its existing policy; a password-change requirement does not suspend an otherwise eligible scheduled backup. |
| Restore, mutation journals, and quota reservation | Resolve the current root with the writer barrier enabled. A reservation made against a retained old path is rejected. Existing database transactions reuse that connection for the root decision. |
| Home/team usage display | Return a bounded durable observation, including freshness or an unknown/unavailable state. A background scan checks the root revision again before publishing. Admission still uses the separate fresh-scan quota policy. |
| User/team deletion and orphan cleanup | Refuse deletion while a move or signed current-location record retains responsibility for either tree. A force flag does not bypass this condition. |
| Automatic trash/version retention | Obey the writer barrier and current namespace. Version unlink and its metadata deletion share a short writer transaction; an unlink failure preserves the record. Versions preserved by a sync replacement remain excluded. |

Publishing an activating/active location, or refreshing its mount identity,
invalidates catalog state in that same transaction. It records a durable root
change event, advances `change_seq`, marks a complete reconcile necessary,
invalidates directory generations, marks catalog content pending with a new
content version, clears old full-text documents and terms, dirties quota
observations, and queues reconciliation. The signed location MAC supplies an
idempotent operation identifier. Worker notifications occur after commit;
durable fallback polling recovers a missed notification.

This also fences work that began before the switch. A completed walk of the
retained source cannot commit after its sequence changes, and an extraction
holding the previous content version cannot republish the old body. Native
capability observations are independently made unavailable until the host
policy matches and successfully observes the new physical root.

The sequence check is accompanied by a current-location check. A caller can
resolve a root before the switch and only begin scanning afterward, or retry
after the destination has already been reconciled. Full scans, incremental
directory refreshes, exact sync-path observations, and missing-directory
tombstones validate that root before observation or cache reuse and again
inside their publishing transaction. A retained source cannot adopt the new
location's sequence. Invalid, activating, or changed-identity locations fail
the operation; the caller's existing authorization decision is still required.

Recovery scans also own the lifecycle of their five SQLite TEMP tables. The
same connection clears those named tables before a scan and after success,
error, or stack unwinding, while preserving unrelated TEMP objects. This
matters in the production connection pool: a second namespace must neither
collide with a previous shadow schema nor inherit its rows. The regression
fixture deliberately reuses one real SQLite connection because the normal
unit-test build disables pooling.

## Content and metadata preservation

Copying is descriptor-relative. Linux `openat2` constrains resolution beneath
the pinned root, disallows symlink traversal, magic links, and mount crossings.
The final symlink inode may be inspected with `O_PATH|O_NOFOLLOW`, and its
literal target is copied without dereferencing it. Regular opens are
nonblocking so a raced FIFO cannot hang an open operation.

The manifest includes raw-byte names, file SHA-256, logical size, hardlink
topology, symlink values, UID/GID, mode, nanosecond mtime, user xattrs, and POSIX
ACL xattrs. Sparse zero regions are recreated as holes. Directory attributes
are applied after descendants. Source fingerprints are checked before/after
copying, and final source/target manifests must agree.

External hardlinks, devices, FIFOs, sockets, nested filesystems, unsupported
inode flags, symlink security xattrs, unknown security/trusted xattrs, fscrypt
policies, and NFSv4 ACLs are rejected. Silently losing those properties would
change storage or authorization semantics. This adapter does not claim
preservation of atime, birth time, ctime, allocation layout, reflink sharing,
filesystem compression flags, or application-consistent multi-file state.

Each target file is staged privately, synced, and renamed at its pinned parent.
Only stale entries under the verified private target may be removed while
reconciling a copy. No copy/verification path removes a source entry. Manifest
memory and entry/byte budgets are bounded; database checkpoints and final
manifest persistence use bounded transactions so a large tree does not hold
SQLite's writer for the entire copy.

## Restart and mount identity

Ordinary requests use the current namespace mapping after their existing ACL
check. A bad mapping MAC, an activating mapping, a symlink/path replacement, or
a device/inode mismatch fails closed. It never falls back to the retained source.

Publishing or refreshing a root invalidates its native-storage capability
observation in the same database transaction. The host policy must explicitly
bind the current destination before re-observation can make it eligible again.
Slow probes compare the root/barrier revision when recording their result, so
a result collected before the switch cannot restore the old binding. Native
workers also compare the current physical root after acquiring the namespace
lock and before every command; a queued approval for the retained source
cannot operate on it after the namespace moved.

After a **completed** move and remount, host root can explicitly run
`refresh-locations`. It requires the authenticated active mapping, a matching
committed move, the same configured destination native GUID and filesystem/pool
identity, a current protected root policy, the namespace native lock, a
read-only retained source, and a writable destination. It refreshes ephemeral
mount/device observations without changing the namespace generation or path.

`refresh-locations` never activates an unfinished move. An unfinished commit
whose kernel version or inode/device observations changed remains unavailable
until a suitable recovery contract can re-establish the old content proof.
Power-cut/remount acceptance for that case is still open. Do not erase the
barrier or modify the mapping directly to bypass it.

## Evidence and remaining acceptance

The local regression suite uses actual disposable files for raw names, sparse
content, links, xattrs, mid-copy interruption, source changes, and same-length
target corruption. Separate fresh-database tests exercise current ACLs,
session/epoch/role revocation, single-use immutable approvals, stale leases,
pending writer admission, signed locations, incomplete manifests, tampered
verification, and retained-source deletion guards. Their synthetic native
observations test API/record validation, **not** Btrfs or ZFS behavior.

The local x86_64 candidate before the subsequent TEMP batching changes passed all **36** tests selected by
`catalog::` (29 catalog and 7 sync-catalog tests), all **27** selected by
`namespace_move`, and the separate SQLite TEMP connection-lifetime test:
**64 passed, 0 failed**. All 895 tests compiled; this targeted run is not a
claim that the complete 895-test suite executed. The exact candidate, source
hashes, commands and outputs are in
[`evidence/r210-move-temp-local-20261017.json`](evidence/r210-move-temp-local-20261017.json).

Separately, GitHub executed the full 895-test Rust suite at integration commit
`a8b078db6e759ececc0b9447a93417c37555302e`: **893 passed, 0 failed, 2 ignored**
in 207.61 seconds. The separate privileged ownership-restore stage also passed
its two tests, and the **complete core workflow succeeded**. Those restore
tests differ from the two ignored cases: actual FFmpeg conversion and Linux
Landlock enforcement require their dedicated environment gates.
The exact commit, step results and log summaries are in
[`evidence/r210-github-success-a8b078d-20261017.json`](evidence/r210-github-success-a8b078d-20261017.json).
This source has the same Rust tree as the preceding integration commit; the
earlier cancelled workflow remains separate historical evidence in
[`evidence/r210-github-initial-ci-20261017.json`](evidence/r210-github-initial-ci-20261017.json).
The later local TEMP staging batch change is outside these CI results.

The subsequent TEMP-only batching source ran the complete local 899-test suite:
**897 passed, 0 failed, 2 environment-only ignored**, in 145.39 seconds. The
later scoped main-cache candidate then compiled all 900 tests and passed
**42 selected tests**: 40 catalog tests and 2 real SQLite connection/cache
tests. Its ordinary server build and the same 1,200-file, 192-request HTTP
smoke also passed, retaining the originally issued cursors across restarts.
That later source's full 900-test suite was not repeated locally. Exact inputs
and the two validation scopes are preserved in
[`evidence/r210-catalog-batch-local-20261017.json`](evidence/r210-catalog-batch-local-20261017.json)
and [`evidence/r210-catalog-cache-local-20261017.json`](evidence/r210-catalog-cache-local-20261017.json).
The four changed source hashes match pushed commit
`fb749d93f6ce810ee097488b5516aed5b04dc713`. Its final GitHub core workflow
completed successfully: **898 passed, 0 failed, 2 environment-only ignored**
out of all 900 tests, in 209.84 seconds. The separate privileged backup tests
passed once each, the official CLI passed 71/71, and every subsequent workflow
step passed. The exact result is retained in
[`evidence/r210-github-success-fb749d9-20261017.json`](evidence/r210-github-success-fb749d9-20261017.json).
This full CI execution remains separate from the local gates and from the
native-kernel movement result below.

The tests include a completed old-root walk, a retry after the new root was
already reconciled, a late exact-path observation, and a missing-directory
tombstone paused just before its publishing transaction. The catalog selection
includes the two same-connection staging regressions after success, a reported
error and stack unwinding. The separate TEMP test checks real SQLite connection
destruction after full-scan retirement. HTTP tests also verify 409 for changed
or reused move requests, 202 for the original valid request, and unchanged
durable jobs/moves/proof state after rejected requests. These checks do not
substitute for the production server/CLI fixture or the native-kernel checks.

`scripts/native_storage_contract.py` creates a new regular-file Btrfs image in
a private mount namespace. Its `namespace_cutover_readonly_prerequisite` result
records existing FD and pre-dirtied shared mmap denial independently of the
snapshot/clone/send/receive contract. A false result means namespace cutover
is unavailable on that tested kernel. The fixture never takes an existing
device, pool, mount, database, server, or policy as an input.

### Executed Oracle refusal and cancellation, 2026-10-17

The actual same-filesystem Btrfs HTTP fixture completed in **23.58 seconds** on
Linux `6.17.0-1019-oracle`, aarch64, using its own fresh 1 GiB file-backed
filesystem in a private mount namespace. The candidate used for that test reports
`r210-integration`, schema 83, source revision
`candidate-dcdaa60e-deltaf89b7d4b`; its SHA-256 is
`1324c9ddebabcbd123a4ebe56984e7645918e3b7b4b592e9fc5849f3d5b78067`.
The `namespace_move` fixture in
[`evidence/r210-native-move-final-20261017.json`](evidence/r210-native-move-final-20261017.json)
records five completed boundary checks:

| Check | Actual result |
| --- | --- |
| Isolated source, target and kernel probe | A new regular-file filesystem, private mount namespace and unnamed probe inode were used. No production pool or data was used. |
| Native metadata admission | Source/target identities and matching native quota properties were observed; the ready preflight still reported content and write denial as unverified. |
| HTTP authorization | Current-administrator, CSRF and closed-DTO boundaries were enforced. |
| Private live copy | `copy` succeeded with phase `copied`; the destination remained private and later source writes were preserved. |
| Unsupported cutover and explicit cancellation | `quiesce` failed with phase `frozen` and `namespace-move-existing-fd-write-not-denied`. A separately approved `cancel` succeeded with phase `cancelled`, preserving the source and private staged tree. |

The native property read back `ro=true`. The pre-dirtied shared mmap was denied,
but the already-open FD could still write. The fixture consequently reports
**`admission_guard_verified: true`, `move_verified: false`, `passed: false` and
exit status 2**. The five checked boundaries verify refusal and safe
cancellation; they do not turn the failed write-barrier prerequisite into a
successful relocation. The fixture unmounted and removed only its own data.

This execution did not reach successful final content verification, mapping
publication/activation, post-publication process restart or remount. ZFS,
cross-pool relocation, reboot/power-loss recovery and SMB remapping remain
unverified. The companion native-storage fixture passed 15/15 independently;
its snapshot/clone/quota/send/receive results do not establish move acceptance.

### Remaining acceptance

Still required before broad STOR03 acceptance:

- Successful full native HTTP relocation on a kernel/backend that denies both
  existing writer types, followed by worker-restart and activation-failure
  recovery fixtures. Keep unsupported-kernel refusal/cancellation in the suite.
- Power-loss recovery with changed mount identities and proof-preserving
  recovery for an unfinished commit.
- Cross-pool encryption/key/outer-block-device equivalence and capacity
  enforcement, including real encrypted datasets and quota inheritance.
- SMB export remapping and independently verified third-party writer isolation.
- Real ZFS execution; large-tree throughput, memory, latency, ENOSPC/quota,
  sustained concurrent activity, ACL corpus, and real browser acceptance.

Relevant upstream contracts:
[Linux openat2](https://man7.org/linux/man-pages/man2/openat2.2.html),
[Btrfs properties](https://btrfs.readthedocs.io/en/latest/btrfs-property.html),
[Btrfs qgroups](https://btrfs.readthedocs.io/en/latest/btrfs-qgroup.html), and
[OpenZFS dataset properties](https://openzfs.github.io/openzfs-docs/man/master/7/zfsprops.7.html).
Those documents describe interfaces; they do not substitute for the actual
kernel and end-to-end acceptance fixtures above.

## Administrator interface

`web/storage-moves.js` presents prepared targets and durable move phases in
the administration page. It enables only actions that fit the current phase
and disables them while a job is queued/running. A preflight is labelled as
not yet content-verified. Source, destination, operation, minimum source
retention, and the effect on writes are reviewed before the shared step-up
dialog obtains an action-bound proof.

The module checks the exact namespace, source generation, native identity
contract, review lifetime, action, and returned job binding. It freezes the
reviewed object in memory, cancels on account/page changes, and performs one
POST per explicitly confirmed action. A lost acknowledgement triggers only
an action-hash GET, never an automatic privileged POST retry. Authentication
proofs are not stored. The shared step-up component closes only its own modal.

`node scripts/storage_moves_ui_test.js` covers these protocol and asynchronous
state boundaries. It does not render a browser DOM. Real browser accessibility,
mobile layout, and the full HTTP/native UI flow remain separate acceptance
requirements.

`scripts/namespace_move_contract.py --execute` exercises the HTTP/native stages
on its own fresh image, then restarts application/host-worker processes and
tests a clean remount with explicit completed-location refresh. If the kernel
cannot block the existing FD/mmap writers, it verifies admission refusal and
approved cancellation while retaining both trees, reports `move_verified:
false`, and exits 2. A negative prerequisite is not a successful relocation.
