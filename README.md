<p align="center">
  <img src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@a76bcb51ab1ee4755e2c2a4e2d37622cc7540d3c/assets/icon.svg" width="80" height="80" alt="Spoke icon">
</p>

<h1 align="center">Spoke</h1>

<p align="center">A native email client for macOS, Windows, iOS and Android.</p>

<p align="center">
  <a href="https://spoke.alvinhua.ng/#downloads"><strong>Download</strong></a> ·
  <a href="./docs/gallery.md">Gallery</a> ·
  <a href="./docs/build.md">Build</a> ·
  <a href="./docs/README.md">Docs</a> ·
  <a href="./docs/support.md">Support</a>
</p>

<p align="center">
  <a href="./docs/gallery.md#inbox"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@4f99fb646c8361fe959fff3ebb3f6149be4dfc38/.github/readme/mac-split-dark.png">
    <img width="100%" src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@4f99fb646c8361fe959fff3ebb3f6149be4dfc38/.github/readme/mac-split.png" alt="The Mac inbox with mailboxes on the left, a revised quote open in the middle and Maya’s Work conversations on the right">
  </picture></a>
</p>

Spoke works with most email providers. Search downloaded mail offline, reply from the address that received a message, and press **E** to archive a conversation. The mail cache and search index are encrypted on disk.

[Download Spoke](https://spoke.alvinhua.ng/#downloads) for Apple silicon Macs, Windows x64 or Android ARM64. Windows has an installer and a portable ZIP. Both are unsigned. See the [release notes and checksums](https://github.com/alvinhhh/spoke/releases/latest). For iOS, [build from source](docs/build.md#ios).

[What’s new](CHANGELOG.md) · [Updating Spoke](docs/updates.md). Version 1.0.2 needs one manual upgrade to receive automatic updates.

Use Microsoft sign-in for Outlook or [mail server settings](docs/mail-servers.md) for IMAP and POP3. Gmail access is under review. If Google shows an unverified app warning, cancel sign-in for now.

## Screenshots

<p align="center">
  <a href="./.github/readme/mac-reply-compact-dark.png"><img src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@79864e3a564849e9e2cac9b5109c87eed4f6a85c/.github/readme/mac-reply-compact-dark.png" width="49%" alt="Replying from Work with the latest price above the editor on Mac"></a>
  <a href="./.github/readme/windows-matched-price.png"><img src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@a76bcb51ab1ee4755e2c2a4e2d37622cc7540d3c/.github/readme/windows-matched-price.png" width="49%" alt="A Windows search for 800 finds the estimate and shows the revised price"></a>
</p>

<p align="center">
  <a href="./.github/readme/android-inbox.png"><img src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@a76bcb51ab1ee4755e2c2a4e2d37622cc7540d3c/.github/readme/android-inbox.png" width="23%" alt="Two accounts in one Android inbox"></a>
  <a href="./.github/readme/iphone-earlier-match.png"><img src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@a76bcb51ab1ee4755e2c2a4e2d37622cc7540d3c/.github/readme/iphone-earlier-match.png" width="23%" alt="An earlier search match and its correction on iPhone"></a>
  <a href="./.github/readme/android-thread.png"><img src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@a76bcb51ab1ee4755e2c2a4e2d37622cc7540d3c/.github/readme/android-thread.png" width="23%" alt="The corrected price and the updated attachment on Android"></a>
  <a href="./.github/readme/android-composer.png"><img src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@a76bcb51ab1ee4755e2c2a4e2d37622cc7540d3c/.github/readme/android-composer.png" width="23%" alt="An Android reply with the original message below the draft"></a>
</p>

<p align="center"><a href="./docs/gallery.md#layouts">Layouts</a> · <a href="./docs/gallery.md#commands-and-search">Search</a> · <a href="./docs/gallery.md#saved-drafts">Drafts</a> · <a href="./docs/gallery.md#follow-ups">Follow-ups</a> · <a href="./docs/gallery.md#writing-tools">Writing tools</a> · <a href="./docs/gallery.md#account-setup">Account setup</a></p>

## Run Spoke

Clone the repository, then follow the steps for [macOS](#macos), [Windows](#windows), [iOS](docs/build.md#ios) or [Android](docs/build.md#android).

```sh
git clone https://github.com/alvinhhh/spoke.git
cd spoke
```

### macOS

Requires Apple silicon, [Rust](https://rustup.rs/), Xcode with command line tools and [XcodeGen](https://github.com/yonaskolb/XcodeGen).

```sh
scripts/run-macos.sh
```

### Windows

Requires an x64 Visual Studio developer shell, Rust MSVC, the Windows SDK, Perl, PowerShell 7.4+ and .NET 11.

```powershell
pwsh -NoProfile -File native/windows/run.ps1
```

See [account setup](docs/build.md#connect-a-mailbox) for provider sign-in and mail server settings.

### Keyboard shortcuts

Press <kbd>Enter</kbd> to open a conversation. Press it again to reply. In the editor, Enter starts a new line. Find more keys in [Settings → Shortcuts](docs/gallery.md#keyboard-shortcuts) on Mac.

| Action | Shortcut |
|---|---|
| Compose | C |
| Next or previous conversation | J / K |
| Reply in the reader | Enter or R |
| Reply all, forward | A / F |
| Add Cc or Bcc | ⌘ Shift C or B on Mac · Ctrl Shift C or B on Windows and Android |
| Select a conversation | X or Space on Mac and in iPad split view |
| Select loaded conversations (up to 500) | ⌘ A on Mac and iPad · Ctrl A on Windows |
| Clear selection | Esc on Mac and iPad · Ctrl Shift A on Windows |
| Done (archive) | E |
| Star or remove star | S |
| Mark read or unread | U |
| Snooze | H |
| Move or label | V or L (Android uses V for Move and L for Labels) |
| Open Inbox, Done or All Mail | G then I, E or A |
| Open [Drafts](docs/gallery.md#saved-drafts), Outbox or Sent | G then D, L or T |
| Open Starred or Follow-ups | G then S or H |
| Undo | Z |
| [Search mail](docs/gallery.md#commands-and-search) | / |
| [Command palette](docs/gallery.md#commands-and-search) | ⌘ K on Mac and iPad · Ctrl K on Windows and Android |
| Send | ⌘ Return on Mac · Ctrl Enter on Windows |
| Send & Done | ⌘ Shift Return on Mac · Ctrl Shift Enter on Windows |
| Review separate messages | ⌥⌘ Return on Mac |

**Done** archives a conversation. Press **Z** to undo or **G** then **E** to browse archived mail. When the last conversation leaves the inbox, [Inbox clear](docs/gallery.md#inbox-zero) links to **Done**.

**Send & Done** moves the conversation to Done after the reply goes out. New replies return to the inbox. On Mac and Android, use the reply toolbar. On iPhone, Windows or a narrow Mac window, open the arrow beside **Send**. Pick a time first for **Schedule & Done**.

[Undo send](docs/gallery.md#undo-send) reopens the draft. You have 10 seconds by default. Choose 5, 10, 20 or 30 seconds in **Settings**. To reschedule a reply, choose [Change time](docs/gallery.md#scheduled-mail) in the conversation. In **Outbox**, check the sending address and choose the message to edit.

[Scheduled mail](docs/notifications.md#scheduled-mail) sends from the device where you queued it. If the device is asleep or offline at the scheduled time, delivery can be late.

Use [Send separately](docs/tracking.md#send-separately) for 2 to 25 people. Each gets an individual message. If you turn on image tracking, **Opens** shows which copy loaded.

The **Sent with Spoke** footer is on by default. Turn it off in **Delivery** on Mac or **Delivery options** on Windows and mobile. [Image tracking and read receipts](docs/tracking.md) start off.

**Mac composer in source builds.** Choose **Aa** to format text, make lists or insert photos. Use ⌘K for a link, ⇧⌘V to paste without formatting and ⌘J for writing tools. Spoke keeps formatting in the local draft and sends both formatted and plain text. If you open a synced draft in Gmail or Outlook, you’ll see the plain text with link destinations and the photos as files.

## Images and writing tools

Spoke shows formatted mail and loads [remote images](docs/privacy.md#remote-content-and-read-receipts) when you open a message by default. Each mailbox has separate **Show formatted email** and **Always load remote images** switches. With either switch off, you can allow individual senders. Embedded pictures work offline.

Writing tools are optional. Choose an [on-device model](docs/device-model.md), [local server](docs/endpoints.md#use-a-local-model) or [cloud provider](docs/endpoints.md#use-a-cloud-provider) for each mailbox. On Mac and Windows, you can also use a [ChatGPT plan](docs/chatgpt-api.md) or [draft a reply with Claude Code](docs/handoff-api.md). Review the destination and text before sharing. On iOS and Android, Outlook, IMAP and POP3 can also use a [paired computer](docs/pairing.md).

**Gmail in source builds.** You can approve one request at a time using ChatGPT, Claude Code or a direct OpenAI or Anthropic API key. [Check the account’s data controls](docs/endpoints.md#gmail) first. Spoke v1.0.2 keeps Gmail writing local.

## Development

The [Rust workspace](Cargo.toml) handles mail, sync, search and account policy. The native clients use [SwiftUI](native/apple), [Jetpack Compose](native/android) and [WinUI 3](native/windows).

Source builds include [related search](docs/gallery.md#commands-and-search). Try `is:related pictures` to find mail about photos. It runs on the device with no model download.

[macOS](docs/build.md#macos) · [Windows](native/windows/README.md) · [iOS](docs/build.md#ios) · [Android](docs/build.md#android)

[Native bindings](docs/bindings.md) · [Tests](docs/verification.md) · [Benchmarks](docs/benchmark.md) · [Privacy](docs/privacy.md) · [Security](SECURITY.md)

[Apache License 2.0](LICENSE) · [Third-party notices](docs/notices.md)
