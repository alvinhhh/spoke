# Windows installation

For a signed x64 MSIX, open the file in App Installer, check the publisher and select **Install**. Launch **Spoke** from Start. An update needs the same package identity and a higher version. Use **Settings → Apps → Installed apps** to uninstall. Back up any local-only data first.

The portable development build is `Spoke-win-x64-development.zip`. Distribution builds use `Spoke-win-x64.zip`. Extract the whole archive to a new folder and open `SpokeMail.exe`. Keep the runtime, engine, handoff executable and resources together. Test migration separately before switching an existing profile between ZIP and MSIX installations.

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
    -IdentityName Example.Spoke -Publisher 'CN=Example' -PublisherDisplayName Example -Version 1.0.0.0
```

The manifest requests full trust for the desktop app and access to the Windows AI models for [optional local writing](device-model.md). Check that the supported Windows SDK accepts the capability and that the app still starts when Windows AI is unavailable. On an eligible PC, test installation, consent, cancellation, editing and refusal with sample mail.

The unsigned result is for signing or submission. Before release, test the signed package on a clean Windows desktop without development tools or a separately installed Windows App Runtime. Check Start activation, WinUI styles, account sign-in, mail sync, handoff, restart, update with account retention and uninstall. Use test accounts and verify where the packaged app stores data. Packaging checks alone cannot establish these behaviors.

## Direct distribution

Set `Publisher` to the exact subject of the trusted signing certificate, including `CN=`. On the authorized signing system, sign a copy with the approved signing service or [SignTool](https://learn.microsoft.com/en-us/windows/msix/package/sign-msix-package-guide). Use SHA-256 for the package digest and the RFC 3161 timestamp. Verify the signed copy with `signtool verify /pa /v <signed.msix>` and check the signer, timestamp and exit code before distribution. Keep the private key on the signing system. A locally trusted test certificate is suitable only for test devices.

## Microsoft Store

Reserve **Spoke** in Partner Center and copy the product identity fields exactly into `IdentityName`, `Publisher` and `PublisherDisplayName`. Build with `-Distribution`, run the Windows App Certification Kit and submit the unsigned x64 MSIX through Partner Center. MakeAppx does not generate an upload archive. Explain the [restricted runFullTrust capability](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/app-capability-declarations#restricted-capabilities) for the WinUI desktop process and native handoff helper in Submission options. Complete the listing, privacy disclosures and certification. [Microsoft signs Store packages](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/publish-first-app).
