# Spoke for Windows

The unpackaged x64 WinUI 3 app uses .NET 11. Its interface is C# with native Windows controls. The shared library owns mail state and provider operations.

## Build and run

From the repository root on Windows x64, install PowerShell 7, the .NET 11 SDK, Windows SDK and the Visual C++ x64 runtime. Build the matching Rust engine for Windows first. With its DLL in the standard release directory, run

```powershell
pwsh -NoProfile -File native/windows/build.ps1 -Library target/release/spoke.dll
Expand-Archive native/windows/Desktop/bin/package/Spoke-win-x64.zip -DestinationPath .\Spoke-win-x64
.\Spoke-win-x64\SpokeMail.exe
```

The script runs the sample against the supplied library, publishes a self-contained folder with the .NET and Windows App SDK runtimes, checks the DLL digest and creates an unsigned ZIP. Keep the extracted files together. This is a development build. There is no installer or Store identity.

On any .NET 11 development host, check the managed sources and run the contract tests with

```sh
pwsh -NoProfile -File native/windows/build.ps1 -CompileOnly
```

The compile target skips Windows-only manifest and resource generation. Run the full binding tests directly with a matching host library, for example on macOS

```sh
dotnet run --project native/windows/Smoke -c Release -- "$PWD/target/debug/libspoke.dylib"
```

These tests use a temporary directory and a random key. They exercise the native interface, paging, archive and undo, search, identity, suggestion review, restart recovery and canceling a scheduled sample send.

## Desktop checks

1. Choose **Try sample inbox**. Inspect the corrected quote in the work mailbox. Search for `renewal` from all accounts, switch mailboxes while typing, and check that old results disappear.
2. Press Esc to return from search. Navigate with J and K. Use E to archive and Z to undo. Use Ctrl or Shift to select multiple rows. Ctrl+K or ? opens commands. Drag the divider or use the width commands.
3. Press R. Confirm the receiving address, type in the message and check that E and Z enter text. Add a synthetic file, set a local schedule and close after **Draft saved**. Restart and open **Drafts**. Confirm the attachment, sender and time. Queue a simulated send and cancel it in **Outbox** before pickup.
4. In a reply, enable local suggestions and inspect the sources. Reject the replacement and verify the original body. Edit while a suggestion runs and verify the result cannot overwrite the edit. Use **Turn off local suggestions** in Commands to revoke access.
5. Use **Accounts** to leave the sample. Sample mail stays separate from connected mail. Verify high contrast, keyboard focus, Narrator, offline state and cancellation on Windows.

## Registration and local data

Sign-in stays unavailable unless the build receives public client IDs. For a development fork, pass `-GoogleClientId` for a Google Desktop app with Gmail modify access, and `-MicrosoftClientId` for an Entra public desktop app with the localhost redirect, personal and organizational accounts, and delegated Mail.ReadWrite and Mail.Send. IDs become assembly metadata. Never supply a client secret. MSAL uses the system browser and manages offline access. Google uses the shared engine’s session and temporary loopback listener.

Storage is under `%LOCALAPPDATA%\SpokeMail`. Windows DPAPI protects the per-store key and per-account snippets, searches, Google refresh token or MSAL cache for the current Windows user. Access tokens are passed to the engine in memory. Removing a connected account clears its credential after Rust accepts the removal. Losing the protected key prevents opening the existing store. The app does not generate a replacement over existing data.

Mail is displayed as selectable plain text. Attachments are fetched on request and saved through a picker with a binary extension. Remote search is explicit in Commands. Local scheduling and sync run while the app is open. The client does not run a background service or claim delivery from a queued state. Provider registration, tenant consent, live sync and delivery, Windows resource packaging and interactive behavior require separate validation.
