<p align="center">
  <img src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@3059e2c20c8f719d01f6e403863d6c67322e3376/assets/icon.svg" width="80" height="80" alt="Spoke icon">
</p>

<h1 align="center">Spoke</h1>

<p align="center">A native email client for macOS, Windows, iOS and Android.</p>

<p align="center">
  <a href="#run-spoke"><strong>Run Spoke</strong></a> ·
  <a href="./docs/gallery.md">Gallery</a> ·
  <a href="./docs/build.md">Build</a> ·
  <a href="./docs/README.md">Docs</a> ·
  <a href="./docs/support.md">Support</a>
</p>

<p align="center">
  <a href="./docs/gallery.md#inbox"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@3059e2c20c8f719d01f6e403863d6c67322e3376/.github/readme/mac-split-dark.png">
    <img width="100%" src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@3059e2c20c8f719d01f6e403863d6c67322e3376/.github/readme/mac-split.png" alt="The Mac inbox with mailboxes on the left, a revised quote open in the middle and Maya’s Work conversations on the right">
  </picture></a>
</p>

Spoke connects directly to your mail server. Search works offline. The mail cache and search index are encrypted on disk. You don’t need a Spoke account or a server of your own.

**Development builds only.** [IMAP, POP3 and SMTP](docs/mail-servers.md) work with an app password. Gmail and Outlook sign-in are pending [OAuth registration](docs/registration.md).

## Screenshots

<p align="center">
  <a href="./.github/readme/windows-quote.png"><img src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@3059e2c20c8f719d01f6e403863d6c67322e3376/.github/readme/windows-quote.png" width="49%" alt="Reading the corrected quote and its attachment details on Windows"></a>
  <a href="./.github/readme/mac-search.png"><img src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@3059e2c20c8f719d01f6e403863d6c67322e3376/.github/readme/mac-search.png" width="49%" alt="Finding an annual filing renewal across all accounts"></a>
</p>

<p align="center">
  <a href="./.github/readme/iphone-earlier-match.png"><img src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@3059e2c20c8f719d01f6e403863d6c67322e3376/.github/readme/iphone-earlier-match.png" width="23%" alt="Finding the first quote and its correction on iPhone"></a>
  <a href="./.github/readme/iphone-changes.png"><img src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@3059e2c20c8f719d01f6e403863d6c67322e3376/.github/readme/iphone-changes.png" width="23%" alt="Reviewing a local rewrite of the reply on iPhone, with the source linked"></a>
  <a href="./.github/readme/android-changes.png"><img src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@3059e2c20c8f719d01f6e403863d6c67322e3376/.github/readme/android-changes.png" width="23%" alt="Reviewing a proposed change to a draft on Android"></a>
  <a href="./.github/readme/android-conversation.png"><img src="https://cdn.jsdelivr.net/gh/alvinhhh/spoke@3059e2c20c8f719d01f6e403863d6c67322e3376/.github/readme/android-conversation.png" width="23%" alt="Checking both messages in the quote thread on Android"></a>
</p>

<p align="center"><a href="./docs/gallery.md#commands-and-search">Search</a> · <a href="./docs/gallery.md#saved-drafts">Drafts</a> · <a href="./docs/gallery.md#follow-ups">Follow-ups</a> · <a href="./docs/README.md#writing-tools">Writing tools</a></p>

## Run Spoke

The sample inbox has two accounts and simulates delivery. No sign-in required.

```sh
git clone https://github.com/alvinhhh/spoke.git
cd spoke
```

### macOS

Requires Apple silicon, [Rust](https://rustup.rs/), Xcode with command line tools and [XcodeGen](https://github.com/yonaskolb/XcodeGen).

```sh
scripts/run-macos.sh --sample
```

The sample resets on quit. Omit `--sample` to use a saved mailbox.

### Windows

Requires an x64 Visual Studio developer shell, Rust MSVC, the Windows SDK, Perl, PowerShell 7.4+ and .NET 11.

```powershell
pwsh -NoProfile -File native/windows/run.ps1
```

Choose **Try sample inbox**.

### Keyboard shortcuts

<kbd>J</kbd> / <kbd>K</kbd> Move between threads · <kbd>R</kbd> Reply · <kbd>E</kbd> Archive · <kbd>Z</kbd> Undo

Use <kbd>⌘ K</kbd> on macOS or <kbd>Ctrl K</kbd> on Windows for the [command palette](docs/gallery.md#commands-and-search).

## Development

The [Rust workspace](Cargo.toml) handles mail, sync, search and account policy. The native clients use [SwiftUI](native/apple), [Jetpack Compose](native/android) and [WinUI 3](native/windows).

[macOS](docs/build.md#macos) · [Windows](native/windows/README.md) · [iOS](docs/build.md#ios) · [Android](docs/build.md#android)

[Native bindings](docs/bindings.md) · [Tests](docs/verification.md) · [Benchmarks](docs/benchmark.md) · [Privacy](docs/privacy.md) · [Security](SECURITY.md)

[Apache License 2.0](LICENSE) · [Third-party notices](docs/notices.md)
