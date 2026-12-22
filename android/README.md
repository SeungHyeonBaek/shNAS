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
- Server: chosen on first start (`ServerActivity`), https only, any port. Installations from before 0.3.0 keep `shnas.cloud`
- Direct data plane: discovered through `/api/v2/upload-token` and accepted only at `upload.<server>`; otherwise the main origin is used

## Build

Set `ANDROID_SDK_ROOT` (or add `local.properties` with `sdk.dir=...`) and run:

```sh
./gradlew clean testDebugUnitTest assembleDebug lintDebug
```

The APK is written to `app/build/outputs/apk/debug/app-debug.apk`.

### Screen tests

`ScreensTest` opens the sign-in, photo backup and upload list screens in Korean and English, light and dark, and saves pictures to `app/build/screens`. It needs an x86-64 host and is skipped on ARM. The Android workflow keeps the pictures as the `android-screens` artifact.

### Compile the Java sources without packaging

Use an isolated checkout or a copy of this `android` directory and the existing
JDK 17 and SDK platform 36. With the wrapper and dependencies already cached:

```sh
JAVA_HOME=/path/to/existing/jdk-17 \
ANDROID_SDK_ROOT=/path/to/existing/android-sdk \
./gradlew --offline --no-daemon --max-workers=2 :app:compileDebugJavaWithJavac
```

This task compiles the current main Java sources and their generated resource
classes without signing or installing an APK. The checked-in wrapper pins
Gradle 9.5.0; `build.gradle` pins Android Gradle Plugin 9.3.0. An offline cache
miss needs the corresponding existing dependency cache before this command can
run. Resource tasks still need an AAPT2 executable compatible with the build
host; an x86-64 SDK executable cannot run directly on an ARM host. The repository
does not include a Docker Android builder definition.

### Continuous compilation

The [Android workflow](../.github/workflows/android.yml) runs on changes to
`android/**` or the workflow itself, and can also be started manually. It uses
Ubuntu 24.04, Temurin JDK 17 and the checked-in Gradle wrapper to run
`:app:compileDebugJavaWithJavac` and `:app:testDebugUnitTest`.

The runner's SDK inventory can change. The workflow checks for platform 36 and
Build Tools 36.0.0, which match the current project's
[AGP 9.3 requirements](https://developer.android.com/build/releases/agp-9-3-0-release-notes).
It installs only missing versions of these two packages through the runner's
existing SDK manager. It does not accept new license agreements. If a required
package cannot be installed with the available tools and the runner's existing
licenses, the workflow fails explicitly. It has read-only repository permissions
and does not sign, publish or install an APK.
See the official [Ubuntu runner inventory](https://github.com/actions/runner-images/blob/main/images/ubuntu/Ubuntu2404-Readme.md)
and [Gradle workflow guide](https://docs.github.com/en/actions/tutorials/build-and-test-code/java-with-gradle).

On 2026-10-17, the current Java sources compiled successfully in an isolated
Oracle checkout using the existing JDK 17, SDK 36 and Gradle 9.5.0 dependency
cache. All 15 existing JVM unit tests passed without failures, errors or skips.
The ARM host used its existing x86 AAPT2 helper with networking disabled. This
is compile and JVM test evidence; it does not establish physical-device
Credential Manager or biometric behavior.

## Security model

Passkey enrollment uses the shell's common fresh-authentication flow. The legacy
native login screen opens the authenticated security settings, where a current
password, TOTP or existing passkey is selected according to the server's methods
contract. A successful login alone does not start enrollment. Registration start
requires a purpose-bound proof in `X-Shnas-Step-Up`; the native API has no
no-argument registration method.

The Android app never sends shNAS login cookies to the direct upload host. The main origin mints a short-lived upload-only Bearer token, and the upload host exposes only resumable/Vault upload endpoints.

Cookies, the native bridge and uploads are bound to the chosen server (`ServerAddress`). Changing the server erases the app's data first, so queued files and sign-ins never reach another server.

Vault passphrases are not stored. The unlocked 256-bit Vault data key remains in memory while the UI is unlocked; a per-upload copy is sealed with Android Keystore so a background transfer can resume after process restart. Server-side Vault data remains AES-256-GCM ciphertext.

`ACTION_OPEN_DOCUMENT` URIs are persisted, so resumable uploads can reopen the same user-selected file after a process restart. Completed jobs erase the sealed Vault key from the queue row.

## Debug install

With a device visible to ADB:

```sh
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

No Play Store account or release-signing setup is required for the debug APK.
