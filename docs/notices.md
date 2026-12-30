# Third-party notices

Each app has to carry the license texts of the software inside it. `scripts/notices.py` writes one file per app and later checks that it still matches the build.

| File | Purpose |
|---|---|
| `notices/<app>/ThirdPartyNotices.txt` | Goes into the app. Every part with its license, then the texts. |
| `notices/inventory/<app>.json` | The same parts for reviewers and tools, with the target, digests of the texts and the open items. |
| `notices/reviewed.json` | Facts that no package states, kept by hand with their sources. |
| `notices/upstream/` | License texts that packages leave out, copied from the projects' own sources. |

The arm64 inventories for macOS, iOS and Android use Rust 1.100.0. Windows x64 uses Rust 1.101.0 (MSVC) and .NET 11.0.1. Use the toolchain that built each binary when regenerating its inventory.

## Sign-in marks

The sign-in buttons use the [Google G](https://developers.google.com/identity/branding-guidelines) and the [Microsoft logo](https://learn.microsoft.com/en-us/entra/identity-platform/howto-add-branding-in-apps). Each button opens the corresponding provider’s authorization flow.

## Commands

```sh
cargo fetch --locked
python3 scripts/notices.py generate --app macos
python3 scripts/notices.py check --app macos --built macos=target/release/libspoke.a
python3 scripts/notices.py check --release --app macos --built macos=Spoke-mac-arm64.zip
```

Python 3.9 or later is enough. The script downloads nothing and reads what a build leaves behind. `--app` limits a run to the apps this computer can build.

| App | Needs |
|---|---|
| All | Cargo's cache, and the Rust toolchain with the app's target |
| Android | Gradle's cache and the report from `./gradlew :app:assembleRelease` |
| Windows | NuGet's cache and the asset file from `build.ps1` |

`check` fails if

- a part, a version or a text differs from the committed files, or someone edited a notice file
- a license is missing, not accepted yet or has no text
- nobody has reviewed the C, assembly or binary files in a crate, or the Rust crates in a NuGet library
- a package differs from the one that Cargo, Gradle or NuGet recorded
- something given with `--built` contains Rust crates that `Cargo.lock` does not select
- a finished app given with `--built` lacks the current notice file.

`--built` takes a static library, a `.app` folder, an IPA, an APK, an Android App Bundle or a ZIP. The checker looks for a single notice file where the installed app reads it. A static library names its crates. A finished binary may only identify a subset in embedded source paths.

CI runs `check` on the native products. It checks the Android APK and App Bundle before and after adding the optional local writer. Changes to pinned dependencies fail the build. Toolchain changes and unresolved items produce warnings. For distribution, run `check --release` against the finished package. That makes either warning a failure.

## What is listed

| Part | Taken from |
|---|---|
| Rust crates | `cargo tree` for what `scripts/build-rust.sh` builds for the app, and the crate archives. On macOS and Windows that includes the `spoke-handoff` helper. |
| Rust standard library | The library files of the installed toolchain |
| SQLCipher, SQLite, OpenSSL | The C sources inside the crates. Apple builds use the system's CommonCrypto instead of OpenSSL. |
| MSAL, GoogleSignIn on Apple systems | `registered.yml` and the pinned Swift packages in `native/apple/Package.resolved`. The default build contains neither. |
| Android libraries | Gradle's report of the release build |
| NuGet packages, .NET, Windows App SDK | NuGet's asset file |

Build tools, procedural macros, tests and system libraries are left out. License headers and copyright lines in source files count as notices too, because some crates have no other record of them.

Where a package offers a choice, Apache-2.0 is used, then MIT. Apache-2.0 is the project's own license and needs only one shared text. The files name both the offer and the choice. Identical texts appear once, and a word-for-word copy of the Apache License becomes a pointer to it. Otherwise only line ends and blank lines change.

Eight Google libraries and the Microsoft runtimes are not open source. They are listed with a link to their terms. Microsoft's notice files leave out the Rust crates in `DWriteCore.dll`, so their notices were added by hand. Any other code inside Google's and Microsoft's ready-made libraries is covered only as far as their own notices go.

The Android build excludes the optional Surface Duo display-mask library because its package contains no license. Check that it stays out of the release dependency report. The Apple build uses the checked-in Swift lockfile. Regenerate it and update the corresponding entries when changing SDK versions.

[Android builds with the local writer](../native/android/README.md#on-device-writing) append the license and indexed third-party notices from the [LiteRT-LM release archive](https://github.com/google-ai-edge/LiteRT-LM/releases/tag/v0.21.0) to the Android notices during packaging. The base inventory stays the same. Keep the verified archive in `target/android-writer` while checking the APK and AAB. The package check compares the runtime and combined notices byte for byte, checks library paths and looks for the JNI entry point. The Gradle check also checks native segment alignment and rejects bundled `.litertlm` files. Model files are obtained separately.

## Checks against packaged software

For Apple builds that include provider SDKs, `scripts/build-apple.sh` runs [check_msal.py](../scripts/check_msal.py). It compares the [MSAL release](https://github.com/AzureAD/microsoft-authentication-library-for-objc/releases/tag/2.19.2), pinned IdentityCore revision, both licenses and the original framework binary hashes. It checks exported arm64 class names against source declarations, verifies linked library names and compares the embedded framework UUIDs with the selected slices. This does not establish source equivalence for private code in the binary.

For Windows, follow the [ZIP verification steps](../native/windows/README.md#build-the-package). The checker compares packaged dependencies with the restored NuGet archives and the Windows App Runtime MSIX inside its package. It checks the notice digest, the .NET runtime version, the launcher’s code and read-only data, WinUI resources, metadata and language files. It also compares the crate paths in the engine and handoff tool with the inventory. `--json` shows file hashes and matching origins. The project binaries still need separate build and runtime checks.

Run the offline regression tests from the project root with `python3 -B -m unittest discover -s scripts -p 'test_*.py'`.

## Distribution review

`open` in `notices/reviewed.json` holds what still needs an answer. Remove an entry once it is settled.

The publisher accepted the Microsoft redistribution conditions for the Windows 1.0.2 installer and portable ZIP on 30 December 2026. The download page links to the [exact terms for this release](https://github.com/alvinhhh/spoke/blob/v1.0.2/notices/windows/ThirdPartyNotices.txt). Both packages also present the terms offline before opening a mailbox.

If you redistribute Spoke, review the [Windows App SDK](https://www.nuget.org/packages/Microsoft.WindowsAppSDK/2.7.2/License), [Windows SDK](https://learn.microsoft.com/en-us/legal/windows-sdk/license) and [.NET Library](https://dotnet.microsoft.com/en-us/dotnet_library_license.htm) terms for your distribution. Review them again when the bundled components or license texts change.

The Windows installer and portable ZIP use the MSVC build of the engine. The inventory does not cover startup code added by the linker. A build using GNU would also need a review of mingw-w64 and GCC components.

## In the apps

A file in the repository is not enough. Each package has to contain its own `ThirdPartyNotices.txt`, and users have to be able to open it. SQLCipher asks for [a place that users can reach](https://www.zetetic.net/sqlcipher/community/), and Google leaves [showing the notices](https://developers.google.com/android/guides/opensource) of its Android libraries to the developer.

## After a dependency change

1. Run `generate` and read the difference in `notices/inventory`.
2. If it stops, look the fact up in the project's own repository and add it to `notices/reviewed.json` with a link. Put a missing text into `notices/upstream`.
3. For a new Rust or SQLCipher release, also compare its texts in `notices/upstream` with the files at that release's tag.
