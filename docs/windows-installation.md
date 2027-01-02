# Windows installation

## Direct download

On x64 Windows 10 build 19041 or later, run `Spoke-Setup.exe`. Setup installs for the current user under `%LOCALAPPDATA%\Programs\Spoke\App` and creates Start menu and desktop shortcuts. It does not request administrator rights. Open **Spoke** from either shortcut.

Close Spoke before installing, updating or uninstalling. Setup stops if the installed or portable app is running under the same Windows account, including in a Remote Desktop session. If you tried to open Spoke during an update, open it again when Setup finishes.

Run a newer setup file to update, or rerun the same version to repair. Setup stages a complete replacement before switching folders. If a shortcut with the same name points elsewhere, move it first. Keep personal files outside the App folder. Setup stops before replacing or removing a folder that contains extra files. To remove the app and its shortcuts, close Spoke and choose **Settings → Apps → Installed apps → Spoke → Uninstall**. Accounts and local mail stay in `%LOCALAPPDATA%\SpokeMail`.

For the portable build, extract the entire `Spoke-win-x64.zip` to a new folder and open `SpokeMail.exe`. Keep the runtime, engine, handoff executable and resources together. The portable build uses the same local profile as the installed app. Moving or deleting the extracted files leaves that profile on the PC. The separate development archive is `Spoke-win-x64-development.zip`.

On first launch, review the [Microsoft component terms](../notices/windows/ThirdPartyNotices.txt). **Decline and exit** closes Spoke before it opens mail. **Accept** saves a digest of the terms under `%LOCALAPPDATA%\SpokeMail`. Both builds use that decision until the terms change. If the terms are missing or incomplete, reinstall Spoke or extract the entire ZIP again.

### Updates

In builds with [automatic checks](updates.md), open **Settings → About → Updates and what’s new** to review changes and download a verified update. Setup reopens Spoke after installation. The portable update opens a new versioned folder beside the old one and uses the existing profile. If the folder is read-only, extract the new ZIP to a writable location.

### Build and verify the direct downloads

Use PowerShell 7.4+, the NSIS 3.13 bundle linked below and 7-Zip with NSIS support. Start with the ZIP produced by `native/windows/build.ps1 -Distribution`. The packager repeats the [dependency and notice checks](../native/windows/README.md#build-the-package) on its private copy before compiling. It needs the x64 MSVC Rust target and cached Cargo sources. Use the matching release engine with `spoke-handoff.exe` next to it. The two client IDs are public registration values. The stable version must match the app assembly and dependency manifest.

```powershell
$direct = './native/windows/installer/direct'
$archive = './native/windows/Desktop/bin/package/Spoke-win-x64.zip'
$output = './dist/windows-1.0.2'
& "$direct/test.ps1"
& "$direct/pack.ps1" -Archive $archive -Output $output -Version 1.0.2 `
    -Library ./target/x86_64-pc-windows-msvc/release/spoke.dll `
    -GoogleClientId $env:GOOGLE_CLIENT_ID -MicrosoftClientId $env:MICROSOFT_CLIENT_ID
& "$direct/verify.ps1" -Archive $archive -Output $output
```

Choose a new output directory. The packager writes an **unsigned** `Spoke-Setup.exe` and a byte-for-byte copy of `Spoke-win-x64.zip`. Verification extracts the installer without running it, checks the NSIS System plugin, setup and uninstall manifests and versions, then compares the removal inventory and every payload hash with the original ZIP. These checks do not establish publisher trust.

Pass `-MakeNSIS` and `-SevenZip` to the packager if the tools are outside PATH. The standalone verifier also accepts `-SevenZip`. The [NSIS 3.13 bundle](https://github.com/electron-userland/electron-builder-binaries/releases/download/nsis%402.0.4/nsis-bundle-3.13.tar.gz) contains `nsis-bundle/windows/makensis.exe` for Windows and the `nsis-bundle/makensis` wrapper for macOS and Linux. Verify archive SHA-256 `c18e9ad9684cf4c5bbd7b768cbf1b056d40771d7bd9ae1b513346452decf89d2` before extracting. For an isolated compile and extraction test, run `test.ps1 -Archive <registered-zip>` with both tool paths. This test derives its references from the input and discards its outputs.

The hosted Windows test launches the portable app and both shortcuts with test registrations. It reviews mail settings without connecting and checks that Setup refuses to replace a running copy. It then runs Setup with `/REOPEN` and checks that the installed app returns to sign-in with its terms receipt and a file in the mail folder intact. Published installers through 1.0.2 skip the restart step. A simulated patch upgrade removes an obsolete managed file. Repair, rollback and uninstall must preserve the profile.

Before release, repeat the walkthrough on a clean x64 Windows desktop as a standard user with a disposable profile. Test an upgrade that drops an obsolete file and confirm that Setup refuses an older build. After uninstall, check the shortcuts and Installed apps entry are gone. Reinstall and open the existing profile.

### Using the engine tested on Windows

When packaging on another host, you can reuse the DLL and handoff program from a successful Windows CI run. Only a manual run on `main` with a recipient certificate saves them. [Anyone with repository read access can download artifacts](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/download-workflow-artifacts), so the job encrypts the two binaries and source revision with [OpenSSL CMS](https://docs.openssl.org/3.5/man1/openssl-cms/) before upload. The artifact expires after one day. Keep the private key and sign-in configuration on the packaging machine.

From a clean checkout of `main`, use GitHub CLI and OpenSSL 3.5 or later. The workflow input accepts only the public certificate.

```sh
umask 077
d=$(mktemp -d)
openssl req -x509 -newkey rsa:3072 -noenc -days 2 -subj '/CN=Spoke engine' \
  -keyout "$d/key.pem" -out "$d/cert.pem"
openssl x509 -in "$d/cert.pem" -outform DER | openssl base64 -A > "$d/public.txt"
gh workflow run ci.yml --ref main -F windows_engine_certificate=@"$d/public.txt"
```

Set `run` to the successful run ID. Check its revision against the local checkout before extracting the files.

```sh
set -eu
sha=$(git rev-parse HEAD)
test "$(gh run view "$run" --json headSha,conclusion --jq '.headSha + " " + .conclusion')" = "$sha success"
gh run download "$run" --name "windows-engine-$sha" --dir "$d"
openssl cms -decrypt -binary -inform DER -in "$d/engine.cms" \
  -inkey "$d/key.pem" -recip "$d/cert.pem" -out "$d/engine.zip"
unzip -n "$d/engine.zip" -d "$d/engine"
test "$(tr -d '\r\n' < "$d/engine/SOURCE")" = "$sha"
shasum -a 256 "$d/engine/spoke.dll" "$d/engine/spoke-handoff.exe"
```

Compare both hashes with **Encrypt the tested Windows engine** in the Windows job log. If either differs, stop. Pass `-Library "$d/engine/spoke.dll"` to `build.ps1 -Distribution` with a host library built from the same revision. Remove the temporary directory after verifying the packages.

## MSIX installation

For a signed x64 MSIX, open the file in App Installer, check the publisher and select **Install**. Launch **Spoke** from Start. An update needs the same package identity and a higher version. Use **Settings → Apps → Installed apps** to uninstall. Back up any local-only data first.

Test migration separately before switching an existing profile between direct downloads and MSIX installations.

## Build an unsigned MSIX

Use PowerShell 7.4 or later from the repository root. On Windows, install the Visual Studio C++ build tools, Windows SDK, NASM, Perl, .NET 11 and Rust with the MSVC target. The engine build uses the [static C runtime](https://doc.rust-lang.org/reference/linkage.html#static-and-dynamic-c-runtimes) and [target-specific flags](https://doc.rust-lang.org/cargo/reference/config.html#buildrustflags). First build the ordinary release engine and `spoke-handoff.exe` for Windows x64. Use the same binaries for the ZIP and MSIX. Install Python 3.9 or later for the [dependency and notice checks](../native/windows/README.md#build-the-package) that run before the distribution ZIP is saved. For release builds, supply the two **public** desktop OAuth client IDs and the public package identity. Do not supply OAuth secrets, certificates or keys to the packaging scripts.

```powershell
./native/windows/build-engine.ps1
$library = './target/x86_64-pc-windows-msvc/release/spoke.dll'
./native/windows/build.ps1 -Library $library -Distribution `
    -GoogleClientId $env:GOOGLE_CLIENT_ID -MicrosoftClientId $env:MICROSOFT_CLIENT_ID

$package = @{
    Library = $library
    IdentityName = $env:MSIX_IDENTITY_NAME
    Publisher = $env:MSIX_PUBLISHER
    PublisherDisplayName = $env:MSIX_PUBLISHER_DISPLAY_NAME
    Version = $env:MSIX_VERSION
    GoogleClientId = $env:GOOGLE_CLIENT_ID
    MicrosoftClientId = $env:MICROSOFT_CLIENT_ID
    Distribution = $true
}
./native/windows/installer/pack.ps1 @package
```

Use `major.minor.build.0`, for example `1.2.3.0`. The major version starts at 1. Each component must fit in 16 bits. The last component is [reserved for the Store](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/app-package-requirements?pivots=store-installer-msix). The package and Start menu display name is **Spoke**.

The packaging step runs offline on x64 Windows with Windows SDK 10.0.22621 or newer, including MakePri and MakeAppx in the standard SDK location. It reads `native/windows/Desktop/bin/package/Spoke-win-x64.zip` and checks it against the supplied engine and adjacent handoff executable. It generates the [desktop manifest](https://learn.microsoft.com/en-us/windows/msix/desktop/desktop-to-uwp-manual-conversion) and icons, [merges the runtime resources](https://learn.microsoft.com/en-us/windows/uwp/app-resources/makepri-exe-format-specific-indexers#pri) under the package name, then [packs and unpacks](https://learn.microsoft.com/en-us/windows/msix/package/create-app-package-with-makeappx-tool) the MSIX. The extracted files must match the staged hashes and pass the app checks. The result is `Spoke-win-x64-<version>-unsigned.msix` next to the ZIP. Existing MSIX files are never replaced.

## Verify the build

Run the portable fixture tests with `pwsh -NoProfile -File native/windows/installer/test.ps1`. Add `-DryRun` to the packaging command on any host to validate the identity inputs and a real ZIP without invoking the Windows SDK. On a cross-build host, pass the path to the Windows DLL used for the ZIP.

After a development build, omit `-Distribution` to use the development ZIP and a separate MSIX filename containing `-development`. Use a test identity for this check. Distribution packaging requires both expected public client IDs and compares them with the embedded values before and after packaging.

```powershell
pwsh -NoProfile -File native/windows/installer/pack.ps1 -Library ./target/x86_64-pc-windows-msvc/release/spoke.dll `
    -IdentityName Example.Spoke -Publisher 'CN=Example' -PublisherDisplayName Example -Version 1.0.2.0
```

The manifest requests full trust for the desktop app and access to the Windows AI models for [optional local writing](device-model.md). Check that the supported Windows SDK accepts the capability and that the app still starts when Windows AI is unavailable. On an eligible PC, test installation, consent, cancellation, editing and refusal with sample mail.

The unsigned result is for signing or submission. Before release, test the signed package on a clean Windows desktop without development tools or a separately installed Windows App Runtime. Check Start activation, WinUI styles, account sign-in, mail sync, handoff, restart, update with account retention and uninstall. Use test accounts and verify where the packaged app stores data. Packaging checks alone cannot establish these behaviors.

## Sign an MSIX for direct distribution

Set `Publisher` to the exact subject of the trusted signing certificate, including `CN=`. On the authorized signing system, sign a copy with the approved signing service or [SignTool](https://learn.microsoft.com/en-us/windows/msix/package/sign-msix-package-guide). Use SHA-256 for the package digest and the RFC 3161 timestamp. Verify the signed copy with `signtool verify /pa /v <signed.msix>` and check the signer, timestamp and exit code before distribution. Keep the private key on the signing system. A locally trusted test certificate is suitable only for test devices.

## Microsoft Store

Reserve **Spoke** in Partner Center and copy the product identity fields exactly into `IdentityName`, `Publisher` and `PublisherDisplayName`. Build with `-Distribution`, run the Windows App Certification Kit and submit the unsigned x64 MSIX through Partner Center. MakeAppx does not generate an upload archive. Explain the [restricted runFullTrust capability](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/app-capability-declarations#restricted-capabilities) for the WinUI desktop process and native handoff helper in Submission options. Complete the listing, privacy disclosures and certification. [Microsoft signs Store packages](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/publish-first-app).
