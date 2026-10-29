# shNAS r205 quality candidate — work checkpoint

Date: 2026-09-17 KST. Branch: improve/r205-20260917.
Working tree: /home/ubuntu/shnas-r205-quality
Evidence: /home/ubuntu/shnas-validation-r205

## Deployment status

**NOT RELEASE APPROVED. NOT DEPLOYED.** Production remains r202. No production database migration, gateway change, backup credential change, or service replacement was performed in this work.
Native candidate: 2.2.3 / r205-quality / SQLite 3.53.2 / schema 73.
Source identity: sha256:27e01c680c992c3a6263bd3536970213e7a9c851f9b0ee27714b9ca64b70416c.

## Implemented

- Search intersects indexed terms inside SQLite before LIMIT. The old per-term truncation could lose matches after 1,024 common-term entries. Repeated query terms are deduplicated, query budgets are explicit, and LIKE fallback escapes literal backslashes before wildcards. Added behavior tests with 1,200 common-term entries, namespace/tombstone isolation and literal punctuation.
- Vault service worker shares same-chunk in-flight requests within a live session. Revocation is checked before/after asynchronous fetch/decryption and before stream enqueue. Closed or replaced sessions cannot repopulate the plaintext cache. Existing already-delivered plaintext cannot be recalled; no zeroization guarantee is claimed.
- Vault zero-byte responses are handled without attempting a nonexistent chunk. Service-worker activation removes only shNAS-owned shell caches. Mobile CSS/JS used by index.html is included in the offline shell.
- Operational warnings belong to the admin page, with a sidebar indicator. Anonymous and ordinary users do not poll readiness. Logout aborts pending requests and rejects late responses, including a race during JSON decoding.
- Added a scoped light/dark interface stylesheet: quieter borders, spacing, readable filenames, mobile control sizing, reduced-motion and focus styles. The optional Persona theme is not restyled.
- Corrected apple-touch-icon href and the main-landmark skip-link target; the actual keyboard focus assertion is still failing and is NOT considered resolved.

## Evidence obtained

- Rust: 498 passed, 0 failed. Optimized native release build succeeded; 87 compiler warnings remain.
- Historical r204 product suite: 68/68 passed against the r204 image, not the new r205 image.
- Vault regression: 6/6 failed before changes and 6/6 passed after changes, using real AES-GCM and controlled asynchronous races. Same-chunk request count changed from 8 to 1 in the synthetic eight-reader case.
- Existing real Chromium vault streaming suite: 38/38 passed with 1 MiB chunks and 38/38 passed with 8 MiB chunks. Chromium sandbox was retained. These are two configurations, not 76 distinct features.
- Operations regression: 6/6 passed. Existing UI contract checks: 12 + 37 passed.
- Expanded browser interactions exercised login, enabling the initially disabled upload feature through the authenticated fixture admin API, folder creation/navigation, file-picker upload, matching text preview, themes, responsive layouts, drawer, reduced motion and logout. A keyboard skip-focus assertion remains open. Earlier upload/mobile failures were fixture/test assumptions, not proven product defects.

## Release blockers / limitations

1. Keyboard skip-focus must be diagnosed and corrected, with the same assertion retained. Do not remove or relax it to approve a release.
2. Public gzip sidecars have not been generated in this fresh worktree. The HTTP integration suite stopped at the gzip assertion. A subsequent asset-preparation request was blocked before execution. Do not package stale sidecars inherited from another image.
3. Re-run the complete HTTP/product/UI tests against one final packaged candidate, then repeat the r204/r205 performance matrix. No end-to-end speedup number is claimed for r205.
4. The last cascade-normalization CSS edit needs its final screen review. Browser screenshots are synthetic localhost fixtures, not production user data.
5. External OAuth/SMTP/Push integrations, real Android/iOS devices and desktop-client interoperation were not tested in this iteration. Prior Google Drive reauthorization and production deployment work remain separate.

Subsequent skip-link script and combined file-transfer/asset-preparation requests were denied by tool safety assessment. They were not retried through alternate execution paths. Native code and current frontend files are retained for the next authorized iteration.
