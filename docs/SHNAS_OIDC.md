# shNAS OIDC single sign-on candidate

Status: source candidate only. Exact production is r146i/schema62 since 2026-08-28. OIDC is introduced by schema56, after the schema55 comments candidate; the current combined source candidate is schema58 because desktop sync tokens and full-text search are additive afterward. None is a production feature until the combined schema migration is explicitly promoted.

## Scope

This implementation supports OpenID Connect Authorization Code flow with PKCE S256. It adds organization login, authenticated self-linking, administrator-managed identity bindings, optional user-only auto-provisioning, an optional required-group claim, login/account UI, audit events, and session revocation on administrative unlink.

It intentionally does not implement SAML, LDAP/AD synchronization, claim-driven administrator elevation, implicit/hybrid flow, password grant, or a generic OAuth login mode.

## Configuration

Leave all four required values empty to disable OIDC. A partial configuration fails startup.

```dotenv
NAS_OIDC_ISSUER=https://id.example/realms/company
NAS_OIDC_CLIENT_ID=shnas
NAS_OIDC_CLIENT_SECRET=replace-with-provider-secret
NAS_OIDC_REDIRECT_URI=https://nas.example/api/v2/oidc/callback
NAS_OIDC_LABEL=Company SSO
NAS_OIDC_AUTO_PROVISION=false
NAS_OIDC_REQUIRED_GROUP=
```

The issuer and redirect URI must use HTTPS. The redirect has one accepted path: `/api/v2/oidc/callback`. Register that exact URI with the provider. The source test fixture alone may use an HTTP loopback issuer.

With auto-provisioning disabled, an existing user first signs in locally and selects **Organization single sign-on** in Settings, or an administrator creates the issuer/subject binding. With auto-provisioning enabled, an unknown subject creates an active `user` account only. OIDC claims can never create or promote an administrator.

If `NAS_OIDC_REQUIRED_GROUP` is set, the ID token must contain that exact string in a `groups` string or array claim. Configure the provider to include it in the ID token.

## Security contract

- Discovery issuer equality is exact. Authorization, token, and JWKS endpoints must be HTTPS, have no credentials or fragments, and redirects are not followed by the internal HTTP client.
- Every login uses a 256-bit random state, nonce, and PKCE verifier. State is HMAC-hashed in SQLite, the verifier is AES-GCM encrypted with state-bound AAD, and the browser binding is an HttpOnly, Secure, SameSite=Lax callback cookie.
- State is single-use, expires after ten minutes, and the live state table has a hard capacity bound.
- ID tokens accept only asymmetric RS, PS, ES, or EdDSA algorithms. Validation requires a unique compatible JWK and verifies signature, exact issuer, audience, `azp` when required, expiry, bounded issued-at time, and constant-time nonce equality. HMAC ID-token algorithms are rejected.
- The client secret is never returned by an API and its Rust Debug representation is redacted.
- Self-linking requires an authenticated session and CSRF token. Administrator link/unlink operations require administrator authentication and CSRF. Unlink revokes all sessions for the affected user in the same transaction.
- OIDC session, CSRF, and device cookies are always Secure; they do not depend on an optional forwarding header.
- Public authorization starts are limited per trusted-proxy-aware client IP, and pending login state has a hard database capacity and ten-minute expiry.
- Audit records store issuer and a SHA-256 subject digest, not the raw subject.

The implementation follows [OpenID Connect Core 1.0](https://openid.net/specs/openid-connect-core-1_0.html) for state, nonce, ID-token, issuer, audience, and authorized-party validation, and [RFC 7636](https://www.rfc-editor.org/rfc/rfc7636) for PKCE S256.

## Current source verification (2026-08-28)

- Optimized combined-source Rust suite: 267/267 passed, including the isolated provider flow, replay rejection, asymmetric-token validation, state encryption, public-start rate limiting, and schema56/57 rollback tests.
- Architecture lint: 24/24 passed. The gate also requires the server capability set to exactly match the strict web DTO and enforces the desktop-sync enrollment boundary.
- JavaScript syntax, Python syntax, Compose rendering, and whitespace checks passed.
- The combined schema58 candidate image migrated a read-only Backup API clone of exact production schema54 twice: `quick_check=ok`, zero foreign-key issues, seven users preserved, all schema55/56/57/58 tables, indexes, and schema58 triggers present, and no second-run state drift.
- The same preflight without schema-change authorization exited 2 with `automatic-rollback-blocked-schema-change:54->57`, proving image-only rollback remains fail-closed.

These checks do not promote the feature. Real-provider staging interoperability, the pre-migration backup/restore rehearsal, and data-plane performance parity remain required.

## Verification evidence required before promotion

1. Full optimized Rust suite, architecture lint, JavaScript syntax/contract checks, and Compose rendering.
2. Schema54 → 55 → 56 migration on two isolated database clones, including quick check, foreign-key check, idempotent second boot, and intentional schema56 collision rollback.
3. The isolated provider fixture must prove discovery, client-secret authentication, PKCE verifier binding, RS256/JWKS validation, account creation/linking, Secure cookies, and state replay rejection.
4. Staging interoperability with the chosen production provider, including key rotation, provider denial, wrong audience, missing required group, clock skew, and unlink/session-revocation drills.
5. A verified pre-migration database backup and a maintenance-mode restore rehearsal. The r144/schema54 image must never be started against a schema55/56/57/58 database.

## Rollback

Schema56 is additive but image-only rollback is unsafe. Stop all candidate writers, restore the complete pre-migration schema54 database bundle, verify `PRAGMA quick_check` and `PRAGMA foreign_key_check`, then start exact r144. Disabling OIDC variables alone is a feature rollback for the candidate image, not a database rollback.
