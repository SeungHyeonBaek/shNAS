# Native storage: execution and recovery contract

This document describes the STOR01/STOR02 implementation. The implementation
status and the evidence from a particular filesystem are separate. A command
adapter, a passing unit test, or a filesystem name does not establish that a
configured appliance can recover from a disk failure.

## Capability states

The native storage API reports these fields for every capability:

| Field | Meaning |
| --- | --- |
| `potential` | The filesystem family can provide this feature in a suitable configuration. |
| `implemented` | shNAS has the corresponding adapter. |
| `supported` | Both the filesystem potential and implementation are present. |
| `configured` | A fresh host observation and an allowed root policy cover the namespace and operation. |
| `active` | The recorded operation/property succeeded for this mapping generation and identity. |
| `verified` | The required operation evidence is recent and belongs to this exact mapping. |
| `available` | The implementation, configuration and verification conditions are all met. |
| `reason`, `checked_at`, `backend_version` | Explain the state and its evidence. |

The old capability booleans are conservative availability projections. Static
filesystem profiles have false availability, even for ZFS and Btrfs. A bcachefs
name does not imply an implemented snapshot adapter. Ext4/XFS advisory quota
accounting does not imply native kernel quota enforcement.

Host observations expire after 300 seconds; successful operation observations
expire after 24 hours. Policy hash, mapping generation and the complete target
identity must match. The worker makes fresh checks regardless of cached API
observations. The UI exposes the states individually and does not label an
`active` but unverified quota as verified.

Separate per-file checksum policy/coverage reporting and repair from redundant
devices are not implemented capabilities. A completed native scrub has its own
state and does not silently enable either claim.

## Root policy and target identity

The privileged worker reads `NAS_NATIVE_STORAGE_POLICY`, defaulting to
`/etc/shnas/native-storage.json`. The file must be a root-owned regular file,
have one hard link and no group/other permissions. Its ancestors must be
root-owned directories protected from replacement. Symlinks are rejected in
every component. Root-owned sticky temporary parents are allowed for disposable
test fixtures.

Namespaces are `shared`, `home:<user-id>` or `team:<folder-id>`. The API resolves
the user's scope through current authorization; the root worker independently
resolves that namespace in its host configuration. Host and application root
configuration must describe the same scope. There is no arbitrary host path,
device, command, shell string or receive URL in an operation request.

Read-only discovery is available through:

```sh
shnas storage-native inspect /srv/shnas-data/shared
```

The result includes the device/inode, mount ID, mount source/root/mountpoint,
filesystem, pool/filesystem identity and exact dataset GUID or subvolume ID/UUID.
Numeric inode/device/mount identifiers use decimal JSON strings so JavaScript
cannot round them during the review/approval round trip.

A ZFS namespace must occupy exactly one dataset root. An ordinary subdirectory
inside a dataset is rejected because a dataset snapshot would also include
other namespaces. A Btrfs namespace must be an actual subvolume root. The
worker refuses changed identities, namespace overlaps, nested mount coverage
gaps and nested dataset/subvolume coverage gaps.

Btrfs subvolume identity is queried at the exact namespace root. The separate
filesystem UUID query uses the observed mountpoint: btrfs-progs 6.6.3 rejects
an unmounted subvolume path passed to `filesystem show --raw`. Discovery and
private snapshot/receive destinations share this rule. The worker retains the
namespace and mountpoint directory descriptors and checks mount ID, source,
root and security options again after the query. Each directory must still
match its own device/inode; Btrfs subvolumes can have distinct device numbers.
The disposable fixture records the legacy and mountpoint query results beside
the production adapter result. Mount-parser regression tests do not by
themselves establish native filesystem readiness.

Example Btrfs policy, using an actual `inspect` result rather than these example
identifiers:

```json
{
  "version": 1,
  "bindings": [{
    "namespace": "shared",
    "backend": "btrfs",
    "path": "/srv/shnas-data/shared",
    "generation": 1,
    "dataset": null,
    "native_id": "256:11111111-2222-3333-4444-555555555555",
    "private_root": "/srv/shnas-private/shared",
    "recovery_dataset": null,
    "recovery_native_id": null,
    "operations": ["snapshot", "clone", "restore-clone", "scrub", "quota", "send", "receive"],
    "quota_ceiling_bytes": 1099511627776,
    "timeout_seconds": 600,
    "stream_max_bytes": 68719476736
  }]
}
```

For ZFS, `dataset` and `native_id` are the exact dataset name and GUID. Clone,
receive and resume also require a separately authorized `recovery_dataset` and
its exact `recovery_native_id`. Recovery datasets must not overlap any live
dataset. Btrfs private snapshots and receive targets must be on the same Btrfs
filesystem as the configured source; this is checked by filesystem UUID.

Validate and refresh the root observation with:

```sh
shnas storage-native validate-policy
shnas storage-native observe
```

`validate-policy` checks the policy contract. It explicitly returns
`filesystem_verified: false`; only `observe` performs host discovery.

## Request and execution flow

The administration screen uses the following interfaces:

| Interface | Contract |
| --- | --- |
| `GET /api/v2/admin/storage/native?scope=...` | Per-scope capability and host observation. |
| `POST /api/v2/admin/storage/native/prepare` | Closed operation DTO → immutable review object and SHA-256 action target. |
| `POST /api/v2/security/reauth` | Existing enrolled factor/password rules; purpose `native-storage`, target equal to the reviewed action hash. |
| `POST /api/v2/admin/storage/native/jobs` | `{v, prepared, step_up_token}` only; consumes the grant and enqueues in one transaction. |
| `GET /api/v2/admin/storage/native/jobs/{id-or-action-hash}` | Submitter-scoped job state; resolves a lost submission acknowledgement without repeating a POST. |
| `GET /api/v2/admin/storage/native/snapshots?scope=...` | Separate native inventory with its recovery guarantees. |

All interfaces require a current administrator session. Mutating HTTP requests
also require CSRF protection. The action binds the submitter, scope, operation,
options, new resource ID, expiry, policy hash, generation and target identity.
Changing any reviewed option invalidates the approval. A consumed grant cannot
authorize another request or another administrator session.

The queue receipt is sealed with the original grant expiry. Before every
privileged command the worker rechecks the current session, user state, role,
factor version, scope permission, job owner/fence/lease and root policy. A
namespace-specific process lock prevents two host workers from operating on the
same private storage at once. Shared background resource admission remains held
for the actual worker lifetime.

Run a configured host worker using the same database and secret as the API:

```sh
shnas storage-native work-once
shnas storage-native worker
```

Native operations have one attempt. They do not automatically retry after a
timeout, crash or ambiguous completion. The deadline is bounded by root policy
(10–7,200 seconds), and the job lease is 7,500 seconds. A worker crash or expired
lease requires inspection of the recorded target and any partial native state.
An expired queued approval requires a new review and proof.

Successful snapshot, stream and receive publication happens with the job-fence
completion transaction. A failed or superseded worker cannot publish an
artifact as ready independently of the job's completion.

## Operation guarantees

| Operation | Implemented behavior | Guarantee limit |
| --- | --- | --- |
| Snapshot | ZFS snapshot or read-only Btrfs subvolume snapshot with exact origin checks. | Filesystem point in time only; nested filesystems are rejected. |
| Clone / restore-clone | New private, read-only copy from an owned recorded snapshot. | Does not replace the live namespace or restore an application-wide DB point. |
| Scrub | Bounded native foreground/wait operation and completion/error readback. | A kernel scrub can continue after its command times out; redundant repair is not claimed. |
| Quota | ZFS quota property or an enabled, consistent Btrfs qgroup limit; exact readback. | Property success alone does not set `write_limit_tested` or verified availability. |
| Send | Full Btrfs send or raw ZFS send from an owned snapshot to a private file. | Local staging is not a remote or independent backup. |
| Receive | Only a recorded, hash-verified root-generated stream; new private target. | Arbitrary uploaded or remote streams and destructive receive flags are refused. |
| Resume | ZFS recorded partial receive; token is read from that exact target, and dry-run source name/GUID must match. | Btrfs resume is unsupported; ZFS interruption/resume still needs an actual ZFS fixture. |

ZFS recovery targets use `canmount=noauto`, remain unmounted/read-only, disable
SMB/NFS sharing and disable device/setuid/exec behavior. The adapter never adds
`receive -F`, recursive receive or live rollback. Btrfs receives run inside their
new private receive directory with `--chroot` and are checked for the expected
received UUID and read-only flag.

External storage commands use fixed executable paths and typed argument
construction. The common runner clears inherited secrets/loader/proxy settings,
uses a separate process group, bounds stdout/stderr and enforces CPU/address
space/file/process/descriptor limits. Stream bytes pass directly through open
private file descriptors, not an in-memory buffer. One sentinel byte above the
accepted stream budget supports exact-limit EOF detection; any excess is
truncated and returns failure before publication. These per-process limits are
not cgroup memory isolation. Native storage commands intentionally do not use
the document renderer's filesystem sandbox because they need their authorized
host storage paths and kernel interfaces.

## Recovery meaning

The native manifest says `consistency: filesystem-only`,
`application_recovery_point: false`, `db_barrier: not-captured` and
`independent_backup: false` where applicable. The filesystem stores file bytes
and native filesystem metadata. Matching shNAS ownership, ACL, share,
authentication and revision database state requires an additional application
barrier/recovery manifest and a corresponding recovery drill.

The existing application-hardlink snapshots retain their existing inventory and
restore flow. Native IDs are not inserted into that flow because its restore
semantics differ. Raw encrypted ZFS streams are supported by the command
adapter, but encryption-key backup, locked-key behavior and independent key
recovery are not verified by that command selection alone.

## Reproducible validation

Unit/API-contract tests cover root policy ownership, unsafe paths and overlaps,
mount prefix/overmount identity, closed operation arguments, exact qgroup
selection, receive restrictions, resume source proof, approval replay/tampering,
transaction rollback and fresh worker authorization/fences. The browser-side
contract tests cover review binding, cancellation, session changes, exact u64
identity strings, conservative capability display and lost acknowledgement
recovery:

```sh
node scripts/storage_native_ui_test.js
python3 scripts/native_storage_contract.py
```

The Python command defaults to a read-only preflight. An actual Btrfs test is:

```sh
sudo python3 scripts/native_storage_contract.py --execute \
  --binary /isolated/candidate/shnas \
  --web /isolated/candidate/web \
  --output /isolated/candidate/native-storage-results.json
```

The test requires an isolated candidate binary. It creates a fresh 1 GiB sparse
regular file, formats only that file and mounts it only in a private mount
namespace. It starts its own loopback server and fresh DB, uses synthetic login
credentials and actual step-up requests, then runs the real root job worker.
It verifies snapshot and clone hashes/modes/read-only behavior, unchanged live
data, kernel `EDQUOT`, send/receive stream integrity, scrub completion, current
admin revocation, nested-subvolume rejection, stream corruption rejection and
root-policy changes between enqueue and execution. Its output includes the
candidate binary hash, runtime version, host kernel/architecture and filesystem
identity. Cleanup unmounts and removes only its own disposable fixture.

The local x86 build host lacks CAP_SYS_ADMIN, Btrfs tools and a registered Btrfs
filesystem. The Oracle ARM host has kernel 6.17.0-1019-oracle, Btrfs support and
btrfs-progs 6.6.3, making that host suitable for the isolated file-backed Btrfs
test. Oracle had no `zfs`/`zpool` commands and no loaded ZFS module at preflight.
The presence of `/dev/zfs` alone is not verification.

### Executed Oracle Btrfs contract, 2026-10-17

The ARM candidate used for this isolated Btrfs contract completed **15/15 checks in 70.906 seconds**
with exit status 0 on
Linux `6.17.0-1019-oracle` with `btrfs-progs v6.6.3`. The complete operation
results, negative cases, host observations, raw diagnostic commands and cleanup
result are retained in the `native_storage` fixture of
[`evidence/r210-native-move-final-20261017.json`](evidence/r210-native-move-final-20261017.json).
The tested server reports `r210-integration`, schema 83, and source revision
`candidate-dcdaa60e-deltaf89b7d4b`; its SHA-256 is
`1324c9ddebabcbd123a4ebe56984e7645918e3b7b4b592e9fc5849f3d5b78067`.
The same evidence records its successful 98.803-second ARM build, source delta
and integration commit `082fc41ea6ae06bfaacf4684c516bc079a8fd959`.
It explicitly records `production_deployed: false`. The earlier 69.104-second
run remains in
[`evidence/r210-native-storage-20261017.json`](evidence/r210-native-storage-20261017.json)
with its own previous candidate identity.

A later ARM binary was built from source commit
`fb749d93f6ce810ee097488b5516aed5b04dc713` and passed a small catalog HTTP smoke;
its identity and scope are recorded in
[`evidence/r210-arm-fb749d9-build-20261017.json`](evidence/r210-arm-fb749d9-build-20261017.json)
and [`R210_INTEGRATION.md`](R210_INTEGRATION.md).
The native and movement checks below remain attributed to the earlier
`1324c9dd…` executable. They were not rerun on that later ARM binary.

| Executed boundary | Observed result |
| --- | --- |
| Fresh file-backed filesystem and native identity | The fixture formatted only its new regular file, used a private mount namespace, and checked the actual subvolume ID, UUID, filesystem mount and root policy. |
| HTTP and queued authorization | Administrator/CSRF/closed DTO restrictions, single-use review binding, lost acknowledgement lookup, current administrator revocation and changed root policy all behaved as required. |
| Native snapshot, clone and restore clone | Hashes, modes and read-only state matched; restore produced a new private clone and preserved live source data. |
| Native quota | The kernel returned `EDQUOT` after 4,161,536 bytes under the 4 MiB test limit. The property-only API result still reported `write_limit_tested: false`; the independent fixture contains the actual enforcement evidence. |
| Full send and receive | A 66,125-byte stream preserved content hash, modes, source UUID and read-only state. Same-length corruption was rejected before receive publication. |
| Scope and inventory | A nested subvolume was rejected, scrub completed without a repair claim, and failed or filesystem-only recovery points were labelled accordingly. |
| Cleanup | The private filesystem was unmounted and only the owned fixture was removed. No production devices, data, service or policy were used. |

This run verifies the Btrfs adapter and fixture on the recorded candidate and
kernel. It does not establish ZFS support, application-database recovery,
independent backup, redundant self-healing or online namespace cutover. The
separate cutover probe observed `ro=true` and denied a pre-dirtied shared mmap,
but an already-open file descriptor could still write. Its result remains
`verified: false`, `existing-writer-barrier-incomplete`.

The same candidate also executed the separate namespace-move HTTP fixture in
23.58 seconds. Its five recorded checks verified private live copying, current
administrator/CSRF/DTO boundaries and the unsupported-kernel refusal followed
by explicit cancellation that preserved both trees. `quiesce` failed with
`namespace-move-existing-fd-write-not-denied`; `cancel` succeeded and left the
move `cancelled`. The result is deliberately `admission_guard_verified: true`,
`move_verified: false`, `passed: false`, exit status **2**. It is evidence that
the guard and cancellation work on this kernel, not a successful relocation.
[NAMESPACE_MOVES.md](NAMESPACE_MOVES.md) records the exact stages and remaining
commit, activation, restart and native-backend acceptance.

Btrfs quota readback accepts the legacy `qgroupid / max_rfer / max_excl`
headings and the observed 6.6.3 `Qgroupid / Max referenced / Max exclusive`
headings in their defined order. The trailing `Path` is display text and may
contain spaces. It never supplies the selected qgroup identity or a quota.
Both native quota operations and migration admission require one exact
subvolume row, raw integer limits, an unambiguous header and complete columns.
Migration additionally requires the `Parent` observation and rejects a parent
hierarchy; unknown output, missing evidence and accounting warnings fail
closed. These parser checks do not disable or replace native enforcement.

At implementation time, actual ZFS pool creation/recovery, interrupted ZFS
resume, encrypted-key recovery, a separate-device restore, corruption/device
fault injection, power-loss recovery and redundant self-healing remain distinct
unverified acceptance gates. The improvement ledger records executed results;
this document does not turn these pending gates into completed capabilities.
