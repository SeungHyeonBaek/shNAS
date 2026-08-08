# shNAS Android

Native Android client for shNAS. This module is intentionally independent from Android Studio and can be built with the Android SDK command-line tools.

## Current target

- Application ID: `cloud.shnas.android` (`cloud.shnas.android.debug` for debug builds)
- minSdk: 26
- target/compileSdk: 36
- JDK: 17
- Android 14+ large transfers: User-Initiated Data Transfer `JobService`
- Android 8-13 fallback: foreground `dataSync` service
- Network: HTTPS only
- Main control plane: `https://shnas.cloud`
- Direct data plane: discovered through `/api/v2/upload-token`; falls back to the main origin if unavailable

## Build

Set `ANDROID_SDK_ROOT` (or add `local.properties` with `sdk.dir=...`) and run:

```sh
./gradlew clean testDebugUnitTest assembleDebug lintDebug
```

The APK is written to `app/build/outputs/apk/debug/app-debug.apk`.

## Security model

The Android app never sends shNAS login cookies to the direct upload host. The main origin mints a short-lived upload-only Bearer token, and nginx exposes only resumable/Vault upload endpoints on `upload.shnas.cloud`.

Vault passphrases are not stored. The unlocked 256-bit Vault data key remains in memory while the UI is unlocked; a per-upload copy is sealed with Android Keystore so a background transfer can resume after process restart. Server-side Vault data remains AES-256-GCM ciphertext.

`ACTION_OPEN_DOCUMENT` URIs are persisted, so resumable uploads can reopen the same user-selected file after a process restart. Completed jobs erase the sealed Vault key from the queue row.

## Debug install

With a device visible to ADB:

```sh
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

No Play Store account or release-signing setup is required for the debug APK.
