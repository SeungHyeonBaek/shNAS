# LDAP / Active Directory candidate (schema59)

## Status

This is a source-only candidate layered on schema58. Production remains exact
r144/schema54 and must not be started against a database that has reached
schema59. No deployment or promotion is authorized by this document.

## Product boundary

schema59 adds organization-directory authentication without turning LDAP data
into an authorization source:

- users authenticate with an exact directory DN returned by a bounded search;
- the search value is RFC4515-escaped and exactly one result is required;
- the persistent mapping uses a configured stable attribute (`entryUUID` for
  LDAP, normally `objectGUID` for Active Directory), including binary values;
- directory usernames and DNs are snapshots, so rename or move does not create
  a second shNAS account;
- automatic provisioning always creates a local `user`, never an `admin`;
- optional group membership is checked from a configured directory attribute;
- an existing local account can link itself only after an authenticated shNAS
  session and a successful directory password bind;
- administrator mapping uses the service-account search and is audited;
- administrator unlink revokes all sessions for the affected local account;
- local TOTP and recovery-code policy still applies to LDAP login;
- the directory password and service-account password are never written to the
  shNAS database or returned by an API.

LDAP is deliberately supplemental. Local users and OIDC remain independent,
and LDAP attributes do not grant shNAS roles or folder permissions.

The group gate currently compares direct values returned by the configured
attribute. Recursive/nested Active Directory group expansion is not claimed;
deployments that require it should expose a server-computed authorization
attribute or keep automatic provisioning disabled and use explicit mappings.

## Transport requirements

Plain LDAP is rejected. Configure exactly one of these modes:

- `ldaps://host:636` with `NAS_LDAP_STARTTLS=false`; or
- `ldap://host:389` with `NAS_LDAP_STARTTLS=true`.

Server-certificate verification remains enabled. Install the issuing CA in the
container trust store; there is no insecure certificate-bypass switch.

## Configuration

The activation quartet is all-or-nothing:

```dotenv
NAS_LDAP_DIRECTORY_ID=corp
NAS_LDAP_URL=ldaps://ldap.example.org:636
NAS_LDAP_BASE_DN=ou=people,dc=example,dc=org
NAS_LDAP_USER_FILTER=(&(objectClass=person)(uid={username}))
```

Typical OpenLDAP settings:

```dotenv
NAS_LDAP_BIND_DN=cn=shnas-reader,ou=services,dc=example,dc=org
NAS_LDAP_BIND_PASSWORD=use-a-secret-store
NAS_LDAP_ID_ATTRIBUTE=entryUUID
NAS_LDAP_USERNAME_ATTRIBUTE=uid
NAS_LDAP_DISPLAY_NAME_ATTRIBUTE=displayName
NAS_LDAP_EMAIL_ATTRIBUTE=mail
NAS_LDAP_GROUP_ATTRIBUTE=memberOf
NAS_LDAP_REQUIRED_GROUP=cn=shnas,ou=groups,dc=example,dc=org
NAS_LDAP_AUTO_PROVISION=false
NAS_LDAP_LABEL=Company directory
```

Typical Active Directory differences:

```dotenv
NAS_LDAP_ID_ATTRIBUTE=objectGUID
NAS_LDAP_USERNAME_ATTRIBUTE=sAMAccountName
NAS_LDAP_USER_FILTER=(&(objectClass=user)(sAMAccountName={username}))
NAS_LDAP_GROUP_ATTRIBUTE=memberOf
```

`NAS_LDAP_DIRECTORY_ID` is the immutable namespace for mappings. Changing it
creates a different identity namespace; do not change it as part of an ordinary
hostname, base-DN, or filter update.

Anonymous search is supported when both bind fields are empty. If one bind field
is set, both are required. A partial activation, a bind secret without the
activation quartet, an invalid filter placeholder, URL credentials, URL query or
fragment, or an unencrypted transport makes startup fail closed.

## API surface

Public:

- `GET /api/v2/ldap/config`
- `POST /api/v2/ldap/login`

Authenticated user:

- `GET /api/v2/ldap/status`
- `POST /api/v2/ldap/link`

Administrator:

- `GET /api/v2/admin/ldap`
- `POST /api/v2/admin/ldap/links`
- `DELETE /api/v2/admin/ldap/links/{user_id}`

The public configuration response contains only enabled state, display label,
and the fixed login path. It never exposes the URL, base DN, bind DN, filter, or
attributes. The administrator overview exposes operational configuration but
not the bind password or stable raw subjects; subjects are shown only as short
SHA-256 hints.

## Schema and rollback

schema59 adds `ldap_identities` with these invariants:

- primary key `(directory_id, subject)` prevents one stable directory identity
  from resolving to two local users;
- unique `(directory_id, user_id)` prevents one local user from accumulating
  multiple identities from the same directory;
- the user foreign key cascades on purge;
- DN, username, email, and display-name snapshots are size-bounded.

After any database reaches schema59, r144/schema54 is not image-only rollback
compatible. Stop all candidate writers, restore the complete verified schema54
database bundle, verify schema/users/`quick_check`/foreign keys, and only then
start exact r144.

## Verification

The release candidate must pass all of the following before promotion can even
be considered:

1. optimized full Rust tests and schema58-to-schema59 migration tests;
2. architecture lint, JavaScript syntax, Compose rendering, and diff hygiene;
3. real TLS LDAP search and user-bind integration, including wrong-password and
   filter-injection rejection;
4. stable-identity behavior across a directory username rename;
5. automatic provisioning as local role `user`, self-link, administrator link,
   unlink, and session revocation;
6. a read-only clone migration of exact production schema54 to schema59 twice;
7. isolated combined HTTP E2E plus ordinary data-plane parity gates;
8. a fresh schema54 rollback bundle and restore rehearsal immediately before an
   explicitly authorized production promotion.
