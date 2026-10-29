# Full-text document search candidate (schema58)

Historical verification record (2026-08-28). The current implementation contract,
including HWP/HWPX, page locations, explicit OCR consent, current ACL/version
fencing and its remaining validation gates, is documented in
[SEARCH_EXTRACTION.md](SEARCH_EXTRACTION.md). Evidence below applies only to
the historical candidate identified here.

Status: source candidate only. Exact production is r146i/schema62 since 2026-08-28. Schema58 is additive after the schema55 comments, schema56 OIDC, and schema57 desktop-sync-token candidates; none of these features is production until an explicit schema-changing promotion completes.

## Product boundary

The existing search endpoint now merges two independently bounded result sets:

- ranked FTS5 matches from file name, path, and extracted body text;
- the existing metadata/name and small-text search fallback.

Full-text hits are returned first and de-duplicated by path. Each full-text hit includes `match_kind: "fulltext"`, a control-character-safe `snippet`, and `search_score`. The response also reports namespace-local indexing counts such as `queued`, `ready`, `too_large`, and `failed`.

The index is namespace-scoped. A home query cannot return another home or shared/team content, and Vault content is not indexed. Only `ready` rows are visible to FTS queries.

## Extraction and job model

Catalog reconciliation schedules idempotent `fulltext.extract` jobs in the durable `core_jobs` queue. The catalog worker processes those jobs outside the request path; an ordinary search never scans the filesystem or invokes a document renderer.

Plain text and source formats are read directly from a retained file descriptor. PDF and Office-family formats are sent to the internal authenticated docrender service, which uses Ghostscript `txtwrite` and LibreOffice conversion as appropriate. The default source limit is 64 MiB and the extracted-text limit is 4 MiB; both are bounded by hard clamps. Unsupported files are skipped and oversized files receive a stable `too_large` state.

## Security and correctness boundary

- Source files are opened with `O_NOFOLLOW|O_CLOEXEC` and kept open throughout extraction.
- Catalog identity and the retained/visible file identities must agree on device, inode, size, nanosecond mtime, and ctime before publication.
- A symlink/path swap, deletion, or concurrent mutation fails closed and never publishes stale or external text.
- FTS publication/removal is transactional through SQLite triggers; queued or failed text is absent from the virtual table.
- User and team namespace deletion removes catalog rows and cascades extracted text, including account-purge erasure.
- User input is tokenized into quoted prefix terms. Raw FTS `MATCH` syntax is never accepted from the API.
- Snippets are normalized and escaped by the web UI before rendering.

## Current verification (2026-08-28)

- Full Rust suite: **274/274 passed**.
- Architecture lint: **24/24 passed**; direct DB-open review remains at its declared ceiling of 400.
- JavaScript syntax, Python migration-preflight syntax, and `docker compose config --quiet`: passed.
- Candidate server image: `sha256:f25b8e4c70abeccda7cbbb4e71bb40530ca14783a6f2f10cb76ab1709817bbee`; `/usr/local/bin/shnas` SHA-256 `a8653df290afe940fd31dc7d812c1d8243b62a858fd2c2a37e1e2d3ef406fd58`.
- Candidate docrender image: `sha256:d419bf4953231641cc500e74736caf15d9dda8059d65cf5ec335b92e27f2f351`.
- Real PDF and DOCX extraction returned the expected multi-line searchable text with `truncated=false`.
- A read-only SQLite Backup API clone of exact production schema54 migrated to schema58 twice: both candidate runs exited 0, all schema55-58 tables/indexes/triggers were present, seven users were preserved, `quick_check=ok`, and foreign-key issues were zero.
- Candidate HTTP E2E logged in to an isolated server, indexed a Rust source fixture through `catalog-worker-once`, and returned a body-only query as `match_kind=fulltext` with a safe snippet and `ready:1`. The same query in the shared namespace returned zero items.
- The schema-changing staged release gate ran against a read-only production clone and reported `candidate_healthy` with schema **54->58**, users **7->7**, `quick_check=ok`, and zero foreign-key issues. Its `promotion_allowed` field is a technical gate result, not operator authorization.
- The reusable combined candidate E2E passed **19/19** checks on isolated storage. It covered comments and `@mention` inbox state, single-use/redacted/scoped/revocable desktop-sync tokens, body-only DOCX search and namespace isolation, plus disabled/unconfigured OIDC fail-closed behavior. A configured external OIDC provider flow was not exercised by this HTTP run; the isolated PKCE/provider flow remains covered by the Rust suite.
- A production-topology parity gate used the same loopback Nginx/X-Accel/sendfile path and six alternating candidate/stable pairs plus three stable/stable controls. All **8/8** predeclared gates passed: candidate/stable median small-GET RPS **0.9701** and p95 **1.0489**, PROPFIND RPS **1.2530** and p95 **0.7551**, warm 256 MiB GET throughput **0.9910** and p95 **1.0194**, and durable 1 MiB PUT throughput **1.0220** and p95 **0.9939**. Stable controls showed host noise, so this proves no stable regression and does not claim a performance improvement.
- Tests cover ranking and namespace isolation, hostile query syntax, ready-only visibility, stale identity rejection, retained-descriptor text extraction, symlink replacement denial, FTS trigger removal, account-purge erasure, migration idempotence, and transactional migration rollback.

These checks did not deploy or restart production.

Canonical release-gate evidence: `.ops-backups/20260828-032249-schema58-candidate-release-gates`.

## Promotion and rollback

The clone migration, combined HTTP E2E, ordinary GET/PROPFIND/PUT parity, candidate-image evidence, and staged health gates above are complete for the current image. Promotion still requires a fresh verified schema54 rollback bundle/restore rehearsal, maintenance-mode writer quiescence, final evidence revalidation, and explicit operator authorization.

Schema58 makes image-only rollback unsafe. After the production database reaches schema58, exact r144/schema54 must never be started against it. A failed promotion must stop all candidate writers, restore the complete pre-migration schema54 database bundle, verify schema/users/`quick_check`/foreign keys, and only then restore exact r144.
