# shNAS server-to-server federation (Open Cloud Mesh)

Last updated: 2026-08-28 KST
Status: source candidate, schema 62, feature flag `federation` **disabled by default**.
Production is unchanged (exact r144 / schema54 / ext4).

## What this closes

Federated server-to-server sharing was one of the five structural gaps that kept
shNAS behind Nextcloud and ownCloud Infinite Scale. A user on one shNAS instance
can now share a file or folder with a user on another instance, and the remote
user reads the real bytes over WebDAV without holding an account on the owning
server.

The wire protocol is Open Cloud Mesh, the same discovery and share-notification
shape Nextcloud and oCIS use, rather than a shNAS-only invention.

## Trust model: allowlist only

shNAS does not accept shares from arbitrary internet hosts. An administrator must
register a peer domain **before** any inbound or outbound traffic is honoured, and
each direction is independently switchable:

- `inbound_enabled` — accept shares that this peer sends us.
- `outbound_enabled` — allow our users to share to this peer.

An unregistered sender is refused, and a share whose owner domain disagrees with
the sending peer is refused, so a registered peer cannot impersonate a third
party.

## Endpoints

| Surface | Route | Auth |
| --- | --- | --- |
| Discovery | `GET /.well-known/ocm`, `GET /ocm-provider` | public when the flag is on |
| Inbound share | `POST /ocm/shares` | peer allowlist + owner/sender agreement |
| Inbound invite accept | `POST /ocm/invite-accepted` | peer allowlist + single-use token |
| Peer administration | `GET/POST /api/v2/admin/federation/peers`, `DELETE .../peers/{domain}` | admin session |
| Outgoing shares | `GET/POST /api/v2/federation/shares`, `DELETE .../shares/{id}` | user session |
| Incoming shares | `GET /api/v2/federation/incoming`, `POST .../incoming/{id}` | user session |
| Invites | `GET/POST /api/v2/federation/invites` | user session |
| Federated data plane | `GET`/`HEAD`/`PROPFIND` on `/ocm/dav/{providerId}` and `/ocm/dav/{providerId}/{path}` | per-share shared secret |

Every one of these surfaces returns 404 while the `federation` flag is disabled.
That uniformity is deliberate: an operator probing a disabled instance cannot
distinguish "feature off" from "route absent".

## Data plane

The remote server presents the per-share `sharedSecret` either as HTTP Basic
(secret in the password field) or as `Authorization: Bearer`. Both are accepted
because real OCM implementations differ.

Enforced properties:

- reads are confined to the shared subtree; `..` and absolute escapes are refused
  with 400, not 500;
- `PROPFIND` supports `Depth: 0` and `Depth: 1` and refuses `infinity`;
- all write methods return 405 — federation is read-only in this release;
- a revoked share stops serving immediately;
- the shared secret never appears in the audit log.

## Network safety

Outbound federation requests are validated before connecting. By default only
globally routable HTTPS peers are allowed, which blocks the classic SSRF pivot
into a private network.

Two environment opt-ins exist because LAN and VPN deployments are a legitimate
NAS use case:

| Variable | Default | Effect |
| --- | --- | --- |
| `NAS_FEDERATION_ALLOW_PRIVATE_PEERS` | off | permit RFC1918 / private-range peers |
| `NAS_FEDERATION_ALLOW_PLAINTEXT_PEERS` | off | permit `http://` peers |

Even with both enabled, the cloud metadata address `169.254.169.254`, other
link-local addresses, multicast, and non-loopback IP literals stay refused. Only
an explicit loopback literal is allowed under the plaintext opt-in, for local
testing.

`NAS_FEDERATION_DOMAIN` sets the domain this instance advertises; otherwise it is
derived from the public upload base. The advertised domain must include the port
when the instance is not on 443.

## Schema 62

`migrate_61_to_62` adds four tables — `federation_peers`,
`federation_outgoing_shares`, `federation_incoming_shares`, `federation_invites`
— and inserts the `federation` feature flag in the **disabled** state. The
migration is idempotent and rolls back every DDL statement on failure, which is
covered by two unit tests.

## Verification

`scripts/schema62_federation_e2e.py` stands up two independent shNAS instances on
a private docker network, registers each as the other's peer, shares real files,
and drives the federated data plane end to end.

Notable checks: real bytes over Basic and Bearer, nested paths, `Depth: 1`
listing, `Depth: infinity` refusal, wrong secret refused, traversal refused,
write methods 405, unregistered sender refused, owner/sender domain mismatch
refused, revoked share stops serving, single-use invite, and secret absence in the
audit log.

## Defects this gate found

The two-instance gate caught five real problems that unit tests had not:

1. `list_peers` answered 200 while the feature flag was disabled, unlike every
   other surface. All twelve surfaces now share one `require_feature` check.
2. The SSRF guard blocked private-range peers unconditionally, which made LAN and
   VPN federation impossible. Replaced with the explicit opt-ins above, keeping
   metadata and loopback blocked regardless.
3. `federation_error` collapsed distinct failures into one opaque code. Real codes
   are now preserved, and anything outside the federation vocabulary is treated as
   an internal fault: 500 to the caller, full chain to the log.
4. Path traversal produced 500 instead of 400. `resolve_in_grant` now rejects
   `..` explicitly, with a unit test.
5. The evidence writer crashed on binary response details.

Points 1 and 2 are the interesting ones: the first was an information leak on a
disabled feature, and the second would have made the feature unusable on exactly
the networks a NAS lives on.

## Limits, stated plainly

- Read-only. Federated writes are not implemented.
- Discovery is allowlist-gated, so there is no open federation directory.
- Interoperability is proven shNAS-to-shNAS. The wire format follows OCM, but no
  live Nextcloud or oCIS peering test has been run yet.
- Not enabled in production. Promotion requires operator authorization.
