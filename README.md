<p align="center">
  <img src="./assets/icon.svg" width="80" height="80" alt="Spoke icon">
</p>

<h1 align="center">Spoke</h1>

<p align="center">Open-source, native email for macOS, Windows, iOS and Android.</p>

<p align="center">
  <a href="#build-the-sample"><strong>Build the sample</strong></a> ·
  <a href="./docs/gallery.md">Gallery</a> ·
  <a href="./docs/build.md">Setup</a> ·
  <a href="./docs/README.md">Docs</a> ·
  <a href="./docs/support.md">Support</a>
</p>

<p align="center">
  <a href="./docs/gallery.md#inbox"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/mac-split-dark.png">
    <img width="100%" src="./.github/readme/mac-split.png" alt="Work and Personal mail on Mac, with a revised quote open beside the inbox">
  </picture></a>
</p>

Spoke connects directly to your mail provider. There’s no Spoke account, server to run or AI subscription to buy. The mail cache and search index are encrypted on your device. Remote content in incoming mail stays blocked. [Privacy](docs/privacy.md)

**In development.** Build from source to try two sample accounts with simulated delivery. There’s no official installer yet.

- **Gmail and Outlook** require sign-in with Google or Microsoft. These buttons will be available after [provider registration](docs/registration.md). Spoke won’t accept an app password for them.
- **Other providers** can connect over [IMAP or POP3 and SMTP](docs/build.md#connect-a-mailbox) with TLS and an app password. [What’s been tested](docs/verification.md)

## What you get

- **One inbox.** Keep accounts together or work through them separately. Search cached mail offline, including a renewal notice in a newsletter.
- **[Keyboard](docs/gallery.md#commands-and-search) and swipe controls.** Move with <kbd>J</kbd> and <kbd>K</kbd>, reply with <kbd>R</kbd> and undo with <kbd>Z</kbd>. On a phone, choose what a swipe does.
- **[Replies in context](docs/gallery.md#earlier-matches).** Search can open an older message. See the latest reply, check attachments and confirm the sending address while you write.
- **Follow-ups.** Snooze a thread, schedule a message or set a reminder that cancels when a reply arrives. [Delivery and reminders](docs/notifications.md)
- **Optional writing tools.** Ask for an editable draft or a summary with links to the conversation. Choose which accounts can use them. [Supported options and limits](docs/README.md#writing-tools)

## Gallery

<p align="center">
  <a href="./.github/readme/windows-quote.png"><img src="./.github/readme/windows-quote.png" width="49%" alt="Reading the corrected quote and its attachment details on Windows"></a>
  <a href="./.github/readme/mac-search.png"><img src="./.github/readme/mac-search.png" width="49%" alt="Finding an annual filing renewal across all accounts"></a>
</p>

<p align="center">
  <a href="./.github/readme/iphone-earlier-match.png"><img src="./.github/readme/iphone-earlier-match.png" width="23%" alt="Finding the first quote and its correction on iPhone"></a>
  <a href="./.github/readme/iphone-changes.png"><img src="./.github/readme/iphone-changes.png" width="23%" alt="Reviewing a local rewrite of the reply on iPhone, with the source linked"></a>
  <a href="./.github/readme/android-changes.png"><img src="./.github/readme/android-changes.png" width="23%" alt="Reviewing a proposed change to a draft on Android"></a>
  <a href="./.github/readme/android-conversation.png"><img src="./.github/readme/android-conversation.png" width="23%" alt="Checking both messages in the quote thread on Android"></a>
</p>

<p align="center"><a href="./docs/gallery.md"><strong>See all four apps in the gallery →</strong></a></p>

## Build the sample

[Windows](docs/build.md#windows) · [macOS](docs/build.md#macos) · [iOS](docs/build.md#ios) · [Android](docs/build.md#android) · [Sample walkthrough](docs/build.md#sample-walkthrough)

### Mac standalone sample

On an Apple silicon Mac, install [Rust](https://rustup.rs/) and Xcode with command line tools. With Homebrew installed, run

```sh
brew install xcodegen
git clone https://github.com/alvinhhh/spoke.git
cd spoke
scripts/build-rust.sh macos
SPOKE_SAMPLE=1 scripts/build-apple.sh macos Release
open target/apple-sample-Release/Build/Products/Release/Spoke.app
```

This build uses a temporary mailbox and skips Keychain. Quitting clears its drafts. Open **Revised quote for the print run**, check the correction from USD 800 to USD 650 and press <kbd>R</kbd> to reply from Work. Press <kbd>⌘</kbd> + <kbd>K</kbd> for commands.

## Development

The [Rust workspace](Cargo.toml) handles mail, sync, search and account policy. The native clients use [SwiftUI](native/apple), [Jetpack Compose](native/android) and [WinUI 3](native/windows).

[Build and test](docs/build.md) · [Native bindings](docs/bindings.md) · [Benchmarks](docs/benchmark.md) · [Report a security issue](SECURITY.md)

[Apache License 2.0](LICENSE) · [Third-party notices](docs/notices.md)
