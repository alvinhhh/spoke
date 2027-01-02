# Spoke for Windows

An unpackaged x64 WinUI 3 app on .NET 11. The interface is C# with native Windows controls. The shared Rust library owns mail state and provider operations.

## Run from source

Open an x64 Visual Studio developer shell with the C++ build tools, Windows SDK, Rust MSVC, Perl, PowerShell 7.4 or later and .NET 11. From the repository root, run

```powershell
pwsh -NoProfile -File native/windows/run.ps1
```

This builds the engine and opens a self-contained app. It starts on the sign-in page with real mailboxes only. Add `-BuildOnly` to print the executable path without starting it. Close Spoke before rebuilding. To make a ZIP with the full package checks, use the commands below.

A [Windows Server 2025 run](https://github.com/alvinhhh/spoke/actions/runs/52052668216/job/160947154441) built the MSVC engine and ZIP, passed 272 contract and 313 native checks, opened the corrected quote and restored a saved reply after a restart. The desktop test also checked row hover, switching the contact between accounts, and undoing a completed follow-up. Notification delivery, saved-account credentials, accessibility and installation still need an interactive Windows PC.

## Build the package

The build is written for any system with PowerShell 7.4 or later and the .NET 11 SDK. Build the Rust engine first, from the same source, for Windows x64 and for the computer you build on. Then run from the repository root

```sh
# Windows x64, with Visual Studio C++ build tools and Rust MSVC
pwsh -NoProfile -File native/windows/build-engine.ps1
pwsh -NoProfile -File native/windows/build.ps1
```

To compare the finished ZIP with the restored NuGet packages and the committed notices, run these additional checks with Python 3.9 or newer.

```sh
pwsh -NoProfile -File native/windows/verify-package.ps1
```

The verifier restores a separate `win-x64` graph to a temporary directory. That includes an archive for the .NET app host even when the Windows SDK already provides it. It uses the installed SDK's dependency pruning data and removes the temporary build files on exit. Use `-Archive` to select another ZIP or `-Python` to select the interpreter. It checks the dependency bytes, .NET runtime configuration, WinUI files, Rust crate paths and notice digest. For `SpokeMail.exe` it compares code and read-only data with the restored .NET app host. Publishing changes the DLL name and adds Spoke’s icon and manifest. A `-Distribution` build runs these checks before moving the ZIP to its final path.

CI adds `-CheckNotices` to compare the inventory with Cargo, the Rust standard library and the same NuGet restore. To run it locally, install the MSVC Rust target and run `cargo fetch --locked` first. [Distribution checks](../../docs/notices.md#commands) also require the toolchain versions to match and all open items to be resolved.

| Parameter | Default |
|---|---|
| `-Library` | `target/x86_64-pc-windows-msvc/release/spoke.dll` on Windows and for [distribution](../../docs/windows-installation.md#using-the-engine-tested-on-windows). Development builds on other hosts use `target/x86_64-pc-windows-gnu/release/spoke.dll`. |
| `-HostLibrary` | On Windows the library above. Elsewhere `target/debug/libspoke.dylib` or `.so`, because only Windows can load the DLL |
| `-GoogleClientId`, `-MicrosoftClientId` | None. See Registration |

The script

1. stops if the Windows engine lacks a call that this client makes,
2. runs the tests against the engine for this computer,
3. publishes a self-contained folder with the .NET and Windows App SDK runtimes,
4. checks the ZIP contents and runs `check-package.ps1` on the extracted files before saving `native/windows/Desktop/bin/package/Spoke-win-x64-development.zip`.

`check-package.ps1` checks that the engine is the file named by `-Library` and that its exports and imports are complete. It also checks the files .NET expects, the WinUI classes registered in the program's manifest, the WinUI styles the app uses, and that the app's own files don't contain the user folder of the computer that built them. An embedded home path fails the check. Outside Windows, `merge-manifest.ps1` does the job of `mt.exe`.

The ZIP is an unsigned development build for Windows 10 version 2004 or later. Keep the unpacked files together and start `SpokeMail.exe`. No runtime has to be installed first. See [Windows installation](../../docs/windows-installation.md) for MSIX packaging, registration and signing checks.

## Installer and portable ZIP

Build the MSVC engine, handoff program and managed app from one revision. On another host, [retrieve the tested Windows engine](../../docs/windows-installation.md#using-the-engine-tested-on-windows) and supply a host library built from the same revision for the binding tests. Use the [direct download instructions](../../docs/windows-installation.md#build-and-verify-the-direct-downloads) with the public desktop client IDs.

The packager extracts Setup and compares its payload, removal inventory and manifests against the portable ZIP before writing either file. Keep the source revision and engine hashes with both outputs. Test both launches, repair, upgrade and removal on Windows.

## Check the sources

```sh
pwsh -NoProfile -File native/windows/build.ps1 -CompileOnly
dotnet run --project native/windows/Smoke -c Release -- "$PWD/target/debug/libspoke.dylib"
```

The first command runs the tests that need no engine and compiles the app. The second runs every test against a library for this computer. They use temporary folders, random keys and sample mail, and take about 15 seconds because two of them wait for real send times.

Before an update, build the smoke executable and native library from the previous release tag in a separate directory. Build the current library for the same host. On a Mac, set `previous` to the previous source directory and run

```sh
dotnet run --project native/windows/Smoke -c Release -- --upgrade-from \
  "$previous/native/windows/Smoke/bin/Release/net11.0/Spoke.Smoke" \
  "$previous/target/debug/libspoke.dylib" "$PWD/target/debug/libspoke.dylib"
```

The old process writes two sample mailboxes, a draft and a scheduled message to a temporary profile. The test interrupts it and opens that same profile with the new library. It checks offline search, message text, senders, recipients, the send time and the attachment. Canceling the scheduled message must recover exactly one editable draft and leave the first draft intact. This checks storage compatibility. Test the Windows installer on Windows as well. The Windows workflow runs this check with the writer from v1.0.2 and the engine from its published portable ZIP. It checks the ZIP against its published SHA-256 before loading the engine.

After a successful `-CompileOnly` run, use this incremental compiler pass for local C# edits:

```powershell
dotnet build native/windows/Desktop/Spoke.Desktop.csproj -c Release --no-restore -p:WindowsAppSDKSelfContained=false -t:Compile
```

This skips restore and smoke tests, reuses intermediate files and leaves existing ZIPs untouched. It does not publish a runnable app or validate a package. Rerun `-CompileOnly` after changing the SDK, project references or package dependencies, and run the full build for engine and package checks.

For binding and UI logic changes, run the host checks without building the WinUI app or loading a native engine:

```powershell
dotnet run --project native/windows/Smoke -c Release -- --contract-only
```

This tests command palette search and binding contracts with synthetic responses. To include native-engine tests on Windows, pass the matching locally built library instead of `--contract-only`:

```powershell
dotnet run --project native/windows/Smoke -c Release -- "$PWD/target/x86_64-pc-windows-msvc/release/spoke.dll"
```

Enter your email address and choose **Continue**. Spoke looks up the domain on this device. For a custom domain, choose the service that hosts the mailbox or **Use IMAP or POP3** to enter server settings. If that’s the only option, Spoke opens the settings directly. To connect another address, use **Add account** in Settings.

For local UI tests, `build.ps1 -SampleApp` creates `Desktop/bin/package/sample/SpokeSample.exe` with its own store and fictional accounts. The test app cannot sync or deliver mail. Packaging rejects it. Run `test-desktop.ps1` on a disposable GitHub-hosted runner.

The Windows CI job builds the package after the compile-only check. Publishing uses its own intermediate files so the earlier build cannot change the embedded WinUI manifest. On a fresh GitHub-hosted desktop, `test-desktop.ps1` runs the extracted app in Windows PowerShell 5.1. It checks that `--sample` opens nothing, that the sign-in page offers no sample mail, and reviews IMAP and SMTP servers without connecting. It then starts `SpokeSample.exe` from `build.ps1 -SampleApp`, opens the corrected quote, verifies the work sender, recipient and subject in a reply, closes the editor without sending and verifies that drafts and settings survive a restart. The From row shows the original message on request, also available with Ctrl+Shift+O. The test checks both amounts in the conversation and returns to the same reply with Esc. It reveals Cc and Bcc beside To and verifies that Cc has focus. An optional conversation screenshot is kept only if it differs from the reply editor. Search checks type a query in the empty field, verify that only matching results remain, move focus to the work result with Enter and return to the same inbox row with Esc. The other keyboard checks open the earlier estimate with Tab and Space, start a reply with R, then verify which conversation comes back after `E Z` and `E E Z`. Each sequence is sent in one burst. The test maximizes the window, presses P twice and checks that keyboard focus stays on the restored conversation as the list changes width. Searching for 800 opens the earlier estimate. Reply must quote the later price of 650 and use the work address. The test refuses machines with existing Spoke data.

On pushes to `main`, the `windows-sample` artifact keeps images of the test app for one day. Inspect account setup, the inbox, contact history, search, conversation previews, replies and follow-ups for spacing, focus and clipping. The test draws only the window of its own process on a fresh hosted machine. It never captures the surrounding desktop. The workflow lists each allowed screenshot by name.

## The window

The inbox is one list under date headings. A click or Enter opens a conversation in its place. Esc, Alt+Left or the back button of the mouse returns. In a window that is wide enough, P shows the message beside the list instead.

Press E or click **Done** to archive a conversation and move to the next one. Press Z to undo, even while the change is saving. Find archived conversations in **Done** or search for them. To put one back, choose **Move to Inbox**.

| Keys | Action |
|---|---|
| J, K | Next, previous |
| Enter | Open the selected conversation, then reply in the reader |
| E, Delete | Done, trash |
| V or L | Move or label |
| H | Snooze until a chosen time |
| S, U | Star, read or unread |
| R, A, F, C | Reply, reply all, forward, new message |
| Z or Ctrl+Z | Undo the last mailbox action or reopen a queued message |
| G then I, E or A | Inbox, Done or All mail |
| G then T, D or L | Sent, Drafts or Outbox |
| G then S, H or G | Starred, Reminders or folders |
| / | Search |
| Ctrl+Enter | Send |
| Ctrl+Shift+Enter | Send & Done for a reply |
| Ctrl+, | Settings |
| Ctrl+Shift+C, Ctrl+Shift+B | Show Cc and Bcc while writing and go to Cc or Bcc |
| Ctrl+Shift+K | Insert a snippet |
| Ctrl+Shift+H | Compare messages above a reply or return to the draft. In a small window, open the conversation in a dialog. |
| Ctrl+Shift+O | Show the original message during a reply |
| Ctrl+Shift+M | Ask a local model |
| Ctrl+Shift+L | Write on this PC in a [packaged install](../../docs/device-model.md) |
| F5, F6 | Refresh, next area of the window |
| Ctrl+K or ? | All commands with their keys |

Hide the shortcuts below the inbox with the close button. To restore them, open **Settings → View → Keyboard shortcuts below the list**.

Opening a conversation marks its loaded messages as read. With the reading pane on, a click, J, K or the arrow keys open it. Mail that arrives while you read stays unread, and so does anything you mark unread with U. To turn this off, open **Settings → View → Mark as read when opened**.

## Rules worth knowing

- **Search.** Typing searches the mail on this device. Enter also asks Google or Microsoft. IMAP and POP3 mailboxes are searched on this device only. `after:` and `before:` take UTC days, such as `after:2026-12-24`.
- **Drafts.** Every edit is saved, encrypted. If a draft changed or disappeared elsewhere in the meantime, the edits continue as a separate draft. A draft that is missing at the provider is uploaded again only on request.
- **Auto-label rules.** In Settings, choose **Manage** for a mailbox. Start from a suggestion or a new rule. Preview works before you save. Only selected messages receive the local label. To label newly synced mail, check **Label newly synced mail** and save. **Undo applied labels** lists earlier batches. In a conversation, **Label** → **Local labels and exceptions** removes or restores a label on one message.
- **Sender cleanup.** Open it in Settings or from a conversation. Check the exact sender, preview eligible conversations, select rows and choose **Review selection**. Confirm with **Mark done**. Use Undo or Z to restore it.
- **Inbox achievements.** Open the mailbox’s entry in Settings to turn tracking on or off or erase progress. Sample mail starts with tracking on. The engine counts the entire mailbox, regardless of search filters. Windows remembers which connected mailboxes opted in with a DPAPI-protected flag.
- **Snippets.** Each mailbox has its own list, which the engine keeps encrypted with its mail. The editor and Settings open the same dialog. Inserting puts plain text at the cursor, and Ctrl+Z takes it back. Deleting can be undone in the dialog and for a moment after it is closed.
- **IMAP and POP3.** **Connect another provider** looks up the address in the engine's own list. Google and Microsoft addresses continue in the browser, other known providers have their servers filled in, and for the rest the user enters them. Before anything connects, a dialog names both servers with username, port and encryption, and only its **Connect** button sends the app password. Other servers make another mailbox, so changing them means removing the mailbox first. Drafts stay on this device. With POP3 every other change does too.
- **Attachments.** Files can total 18 MB per message. Known document types keep their extension when saved, anything else is saved as `.bin`. Windows is told that the file came from the internet.
- **Follow-up alerts.** Turn them on per mailbox in Settings. A local alert says “Follow-up due” without mail content. When Windows blocks notifications, check the notice in the window. Spoke cannot check new reminders while closed.
- **Sending.** The Outbox exists on this device only. Messages leave while Spoke is open and online, and closing with a message about to leave asks first. A message can be taken back until it is handed to the provider. A queued message can also be moved to another time from the Outbox, where it stays queued while the time is chosen. For a new message with 2 to 25 people in To and nobody in Cc or Bcc, the arrow beside Send offers **Send separately…**. Each person gets their own message with only their address in To. Undo and a new time apply to all of them until the first one starts, and after that each one has its own row in the Outbox. After that, an ordinary Send of the same draft to more than one person always asks first, because everyone would see the addresses in To and Cc. Closing the draft or restarting Spoke keeps the offer. Forwards and recovered copies don’t have it. If the original draft was changed or sent somewhere else meanwhile, Spoke sends none of the separate messages and holds them in the Outbox, where the draft can be edited again. If delivery is not confirmed, Spoke never sends it again on its own.
- **Suggestions.** They are off until turned on for a mailbox. A suggestion shows the messages it is based on, changes nothing before it is accepted, and is refused if the draft or conversation changed meanwhile.
- **Writing style and prepared replies.** Both need local suggestions, and turning those off erases the style. A style is learned only from the sent messages chosen for it and keeps their greeting and spacing, not their text. A reply is prepared when you start to answer a message that asks for something. It waits above the fields, counts once toward the daily limit, and is neither saved nor sent without your review. Excluding a domain also excludes its subdomains.
- **Delivery options.** Open **Settings → Delivery options → Manage** to set mailbox defaults. Turn off the **Sent with Spoke** link there or uncheck it in one draft. Read receipts and [image tracking](../../docs/tracking.md) are off by default. Choose Spoke’s service or enter another service address. Confirm the address, then turn on tracking separately. Open **Tracked images** and select a message to **Check now** or **Stop tracking**. A load can come from a proxy or scanner.
- **Reading.** Each mailbox has separate **Show formatted email** and **Always load remote images** switches. Both start on. Existing image choices and sender exceptions stay in effect. Loading [remote images](../../docs/privacy.md#remote-content-and-read-receipts) can tell senders when you open mail. Spam and Trash always ask. Spoke blocks suspected tracking pixels but can miss some. The reader uses native text and tables, with plain text for body search matches. Opening an older message can download that message again to recover its formatting. If needed, choose **Load formatted email**.
- **Writing tools.** Choose **Model provider** in Settings and select an API or a server on this PC. In a draft, choose **Ask a model**. For Gmail in source builds, [check data controls](../../docs/endpoints.md#gmail) before using OpenAI, Anthropic or Claude Code. Check the text, destination and possible charges before approving. Review the suggestion before replacing the message. Editing the draft cancels the request. Cancellation cannot recall text already sent.
- **ChatGPT.** Connected mailboxes offer **Ask ChatGPT** in the composer's More menu and command palette. Connect the mailbox's ChatGPT plan in Settings and test a model first. Sample mail uses built-in examples on its ChatGPT settings page instead. Gmail requires a fresh confirmation that training is off. Version 1.0.2 keeps Gmail writing local. The direct installer and portable ZIP do not offer **Write on this PC**, which needs an MSIX package identity, a supported Windows version and compatible Windows AI hardware and runtime.

## Check on Windows

1. Run `build.ps1 -SampleApp` and start `SpokeSample.exe`. Check that the inbox is marked **Sample mail** and that Settings offers no way to add a mailbox. Go through the list with J, K, Enter and Esc. Hover over a row, right-click it, and select several rows with Ctrl or Shift. Click **Done**, then press Z.
2. Resize from full screen to the narrowest width, with Windows text size at 100% and 200%. Turn on the reading pane, drag its edge and move the edge with the arrow keys.
3. Compare light, dark and a contrast theme. Use Narrator on the list, a message, the editor and the notices.
4. Press R. Check that letters type text. Attach a file, schedule the message, press Esc and restart the app. The draft keeps its file and time. Send it and take it back in the Outbox.
5. Search for `renewal`, then use the filters and a saved search. Old results must not come back while typing. Press Esc while the list is changing, then again after opening a saved search and focusing a result. In both cases, check the first inbox row and keyboard focus.
6. Turn on local suggestions in Settings. Ask for one in a reply, open its sources, keep your message, then replace it and undo.
7. Press Ctrl+Shift+K in a message with some text selected. Insert a snippet with the keyboard alone and press Ctrl+Z. The selected text comes back. Add, edit and delete a snippet, undo that, and try to close the window with an unsaved one.
8. Choose **Connect another provider** and enter an address at a domain of your own. Check with Narrator that both servers are read before **Connect**. Use a test mailbox with an app password. Try a wrong password, cancel while it signs in, connect, and use **Sign in again** in Settings.
9. With registered client IDs, sign in to a test account at each provider. Cancel once while the browser is open, decline access once, and use **Sign in again** in Settings once. Send and receive with the window in the foreground the whole time. Unplug the network, reconnect, and remove the mailbox.
10. In sample mail, use Ctrl+K to open **Auto-label rules**. With Narrator, change a suggestion, preview before saving, select one row with Space, then apply. Check the other rows are unchanged. Remove the label in the conversation and restore it. Check that undoing the batch preserves the manual correction.
11. Open **Sender cleanup** on a conversation. Check the address, select eligible rows, cancel the final confirmation and confirm that nothing moved. With eligible sample data, repeat and confirm, then press Z in the inbox.
12. Check **Inbox achievements** separately for each sample mailbox. Search for something absent, then verify a nonempty inbox still counts as nonempty. Turn tracking off, restart and verify the setting. Turn it on, reset and verify the progress is cleared and tracking is off.
13. In a sample mailbox, choose **Model provider** → **Manage**, select Ollama and enter a fictional model ID. Check both setup confirmations. Setup needs no running server. Press Ctrl+Shift+M in a sample reply and check that the review shows the canonical address, both text inputs and fresh confirmations. Cancel before sending. Disconnect in Settings and check the other sample mailbox is unchanged. In a connected test mailbox, **Local model server** should offer only Ollama, LM Studio and the two compatible servers. Check that `https://example.com/v1`, `http://192.168.0.2/v1` and a model ID ending in `:cloud` are refused.
14. In a sample mailbox, open **Delivery options → Manage**. Switch sample opens on, turn the footer off and save. Start a message. Check that the footer is off and the sample opens setting is still on. Toggle the footer in that draft and reopen it. Check that a new draft still uses the mailbox default.
15. With a test mailbox and an image service of your own, send a message to yourself with a tracked image. Load it elsewhere and choose **Check now**. Unplug the network, then try **Check now** and **Stop tracking…**. The earlier result stays, and the deletion is listed as not confirmed. Reconnect and choose **Retry deletion…**. With more than 100 images, check that **Load more** moves the focus to the first added row.
16. In a sample mailbox, open **Writing style** in Settings, select two sent messages with Space and learn a style. Edit the greeting, then clear the style. Turn on **Prepared replies** and answer an unread question. Check with Narrator that the reply above the fields is read while the focus stays in the message, and that typing closes it. Then try **Review**, **Dismiss** and **Pause**.

## Registration and local data

Google and Microsoft sign-in stays unavailable unless the build receives public client IDs. IMAP and POP3 need no registration. Pass `-GoogleClientId` for a Google desktop app with Gmail modify access. Pass `-MicrosoftClientId` for an Entra public client with the redirect `http://localhost`, personal and organizational accounts, and the delegated permissions User.Read, Mail.ReadWrite and Mail.Send. The IDs become assembly metadata. Never supply a client secret. Both providers sign in through the system browser. The package carries `ThirdPartyNotices.txt`, described in [notices.md](../../docs/notices.md).

Files are in `%LOCALAPPDATA%\SpokeMail`. Windows DPAPI protects store keys, Google refresh tokens, MSAL caches, app passwords, model API keys and window appearance for the current Windows user. Model keys belong to the mailbox generation, provider and API base. Changing only the model can retain the key. Changing destination, disconnecting or removing the mailbox clears its previous key. Access tokens stay in memory. Without its key an existing store cannot be opened, and the app does not replace the key. Sample mail, which only the test program opens, has a store of its own.

Removing a mailbox deletes its mail and saved sign-in from this device, and asks again if it has unsent mail. Mail is shown as plain text. The app does nothing in the background once it is closed.

## Measuring the inbox

Use the [Windows benchmark](../../docs/windows-benchmark.md) to build an isolated client and measure search, reading, archive and undo against 50,000 synthetic messages. The package check rejects that engine for distribution.

For benchmark changes, check the receipt reader separately from the WinUI compile and portable measurement checks:

```powershell
pwsh -NoProfile -File native/windows/benchmark.ps1 check
pwsh -NoProfile -File native/windows/benchmark.ps1 compile
```

Both commands work on any supported build host. On Windows, this short synthetic UI run builds an isolated app and checks its published binding before opening it:

```powershell
pwsh -NoProfile -File native/windows/benchmark.ps1 run -Smoke -Launches 1
```

It covers the portable checks from `compile`, so a separate `compile` is unnecessary before this run. With `-App`, the script reuses that app without building or running the portable checks. Smoke timings do not qualify performance targets.
