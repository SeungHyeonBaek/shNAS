# r205 QA5 transport hardening — 2026-09-18 KST

Base commit: 029807c6be66b14753c449e7d5969982cdf60755.
Production services, data, database and credentials are unchanged.

## Implemented
- Bind direct capabilities to account ID and session generation; publish immutable value snapshots.
- Replace the capability state cell on reset; abort pending token requests. Old completions may neither clear new pending work nor repopulate old state.
- Validate context before transfer/fallback and after headers and JSON decoding. Sequential resumable chunks use the guarded body reader.
- One caller may cancel its wait without cancelling the shared capability request for others. Abort listeners are removed on completion/cancellation.
- Retain one same-session transient fallback. Do not clear a newer valid token when an older transfer fails. Enforce cookie omission and no-store on direct fetch even when options disagree.
- Version current application and worker caches together and regenerate verified gzip sidecars.

## Tests
Original transport scenarios are retained: before 8/22, after 22/22.
Expanded controlled-function suite: before 13/36, after 36/36; not a count of independent security vulnerabilities.
Expanded browser suite adds actual picker destination checks through the fixture server and real UI logout with deliberately delayed synthetic capability responses.
No external endpoint or production token is used in controlled transport tests.

## Release scope
QA candidate only, no deployment. The Rust executable is unchanged from QA3 and is hash-verified rather than claimed as a new Rust build.
Current image, browser and HTTP results live in /home/ubuntu/shnas-validation-r205/qa5.
Do not reuse historical QA4 results as QA5 evidence. Final receipts are recorded after execution.
Aborting or discarding client responses cannot undo a write already accepted by a server.
External OAuth/SMTP/Push, production cutover/restore drills and real mobile/desktop devices remain outside this iteration.
