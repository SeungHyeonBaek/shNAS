# Local main-cache model evidence

The adjacent `.py` and `.json` files are byte-for-byte evidence snapshots of
`/workspace/scratch/9aeddb690089/shnas-catalog-main-cache-probe.py` and
`/workspace/scratch/9aeddb690089/shnas-catalog-main-cache-probe.json`. The script
retains its original scratch and source-repository paths; this snapshot is not
a portable benchmark entry point. The report records the exact source hashes
read for the experiment, before the subsequent scoped cache product change.

- Script SHA-256: `3a7ee5c5cc053dddbbfd37293ce7012ab4361c5432881542e2b722632ca110e6`
- Report SHA-256: `e409d72f12e0f566ecd745a02cabd731bf3cd610c98bc21c9b79bf1c5c1923d7`

## Scope

Four independent local Python SQLite 3.53.1 x86_64 processes used fresh private
databases in the fixed cache order 2, 16, 16, 2 MiB. Each case staged identical
12,000 synthetic flat metadata rows and 60,000 terms. No source files, shNAS
binary, production database or Oracle workload were opened by this model.

The measured transaction executed the exact production bulk `file_catalog`
and `catalog_terms` INSERT SELECT statements. Table definitions, catalog column
migrations, all relevant indexes, and the three catalog-to-dirty-ID triggers
were extracted from the recorded sources. This includes nine explicit catalog
indexes plus its primary-key index, and both explicit term indexes plus its
primary-key index. Unrelated tables, the surrounding full reconciliation,
directory aggregates, fulltext scheduling, quota and sync projection were
omitted. All target rows were new and the legacy sync table was empty. SQLite's
actual `randomblob` file IDs varied between cases, while metadata, term values
and TEMP insertion order were identical.

## Observations

These are means of the two cases at each setting; raw per-case values remain
in the JSON. Compilation could run concurrently, so elapsed times do not
establish a performance advantage for the product.

| Process counter during the main transaction | 2 MiB | 16 MiB |
| --- | ---: | ---: |
| `rchar` bytes | 1,105,889,374 | 87,784,378 |
| `wchar` bytes | 1,035,988,636 | 101,011,952 |
| `syscw` | 272,951 | 47,216.5 |
| `write_bytes` | 84,541,440 | 97,200,128 |
| `cancelled_write_bytes` | 3,174,400 | 15,872,000 |

The model supports a reduction in logical write volume (90.25%) and write
syscalls (82.70%) for these two SQL statements. It does **not** support a
reduction in physical media writes: `write_bytes` increased, cancellation is
reported separately, and neither counter is a measurement of actual media or
net writes. The counters include this process's main and TEMP SQLite work.

RSS immediately after the transaction was approximately 29.64 MB versus
45.93 MB. Final database sizes were approximately 40.55 MB at both settings;
this exceeded both requested cache targets. RSS samples and process high-water
readings include fixture preparation and are not a strict cache memory bound.

WAL, synchronous FULL, secure deletion, foreign keys, automatic checkpoints,
FILE TEMP storage and the TEMP cache were unchanged. Cache spilling remained
enabled; the main spill threshold naturally followed the larger cache target.
Connection-close I/O was measured separately after row-count and foreign-key
verification. All four cases produced the expected catalog, term and dirty-ID
counts with no foreign-key violations.

This isolated result justifies evaluating a bounded main-page cache on the
retired full-reconciliation connection. It does not identify the dominant
phase of the separate million-file run, predict its latency, change its gates,
or establish performance relative to another NAS product.
