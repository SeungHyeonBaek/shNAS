# QA15: secure-folder drag and media fixes

Date: 2026-09-20 (Asia/Seoul)
Scope: candidate source only. Production has not been replaced. The backend binary, storage format, encryption scheme and existing CSS remain unchanged. All browser scenarios use a temporary, loopback-only server and synthetic files, not the user's secure-folder contents.

## Reproduced and fixed

The identical final 20-check Chromium scenario has 8 failing checks against the saved QA14 web baseline and passes all 20 against the corrected source. The baseline and every intermediate failed report remain under `/home/ubuntu/shnas-validation-r205/qa15-vault`.

Gallery cards did not start the internal move operation. Their images could instead start an ordinary browser image drag. Gallery cards now use the same authenticated move path as list rows, and image dragging is disabled. Metadata-scan and virtual-scroll rendering cannot detach an active source. The Persona console copied breadcrumb HTML and click behavior, but lost drop behavior; the visible proxy now forwards drag events to the existing original controls without replacing active drop targets.

A thumbnail's attempted flag previously blocked all future generation after a failed or skipped attempt. Missing thumbnails now receive bounded retries per unlock, and failed local upload generation does not mark permanent completion. Metadata-ready and timer expiration are no longer accepted as proof of a decoded video frame. Waiting is abortable, bounded and cleaned up on completion. Video thumbnails use the encrypted range stream whenever that layout is supported; this avoids the former complete-file read for the 25 MiB MP4 test. Small or nonstreamable formats still retain the bounded fallback path. A valid decoded JPEG is verified, not merely an HTTP success.

Range video playback preloads a frame and retains the existing loading state until actual frame readiness. A lost worker stream receives one fresh-session retry, preserving media state where possible, before a real error is shown. Random session identifiers prevent two documents opening the same item from colliding. Closing a stream aborts its outstanding network requests without cancelling other sessions. Locking purges decrypted URLs and pending media work. Foreground playback takes priority over new background thumbnail decoding.

## Validation and limits

Source browser: 20/20. New lifecycle tests: 12/12. Existing worker regression: 6/6; range mapping: 47/47; worker stream: 38/38; list stability: 41/41; worker gate: 6/6; gallery/shared: 37/37. Existing pagination: 6/6. The shell assertion versions were updated from QA14 to QA15, while retaining all source-presence and precache checks. All 18 CSS files, stylesheet references and visible static HTML remain invariant.

Browser-delivered source SHA-256 is checked, including gzip delivery. Source and compressed assets must match before packaging. Initial stale-gzip and test hit-target/timing failures are retained as diagnostic history; they are not counted as product successes. Native drag tests include a short final pointer dwell so Chromium delivers its real dragover before releasing. The reconnection scenario deliberately closes the synthetic worker stream and uses a fresh resource query to prevent the native decoder from reusing its buffered sample.

These are localhost H.264/MP4 tests. They do not establish a speedup over the user's actual network, or prove all browsers/codecs/devices work. Existing already-stored black thumbnails are not blindly deleted or regenerated en masse. No bulk operation on real files was performed. QA12 recovery concerns remain separate release blockers.

## Reproduction

From the repository root, place an 8-second H.264 test-pattern clip at `/home/ubuntu/shnas-validation-r205/qa15-vault/clip.mp4` using ffmpeg (`testsrc2=size=480x270:rate=24`, libx264, yuv420p, faststart). The browser appends a valid 24 MiB MP4 free atom before synthetic encrypted upload.

```sh
node scripts/r205_vault_session_test.js
python3 scripts/r205_style_invariants.py
python3 scripts/r205_vault_ui_launch.py --binary .release-target/release-optimized/shnas --web web --output /home/ubuntu/shnas-validation-r205/qa15-vault/verified --label verified
python3 scripts/r205_package_vault.py
```

The packaging command checks current browser-source hashes, gzip contents, the unchanged backend binary and every packaged web asset. It then runs the same browser scenario against an isolated container using the image's own static assets, without mounting the repository web directory. Inspect `image-receipt.json` and its `packaged_browser_passed` field for the actual packaging result. This document alone does not assert deployment or packaging success.
