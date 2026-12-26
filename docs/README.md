# Spoke documentation

[Gallery](gallery.md) · [Build and test](build.md) · [Platform status](verification.md) · [Support](support.md)

## Using Spoke

- [Try both sample accounts](build.md#sample-walkthrough)
- [IMAP, POP3 and SMTP settings](mail-servers.md)
- [Automatic labels and sender cleanup](rules.md)
- [Reusable snippets](snippets.md)
- [Reminders and background delivery](notifications.md)
- [Tracking pixels and receipt requests](tracking.md)
- [Mail storage and data use](privacy.md)

## Writing tools

Writing assistance is optional for each mailbox. Local templates, summaries and search work without an external service. A suggestion stays separate until you accept it. You control the recipients, attachments and send action.

[On-device drafting](device-model.md) uses Apple Intelligence on supported Apple devices, Phi Silica on eligible Windows PCs with the MSIX installed, or a local model in the optional Android build.

These development builds limit [ChatGPT](chatgpt-api.md), [model endpoints](endpoints.md), [Claude Code handoff](handoff-api.md) and [desktop pairing](pairing.md) to synthetic mail. Read [how each route uses data](privacy.md) and [why installed Codex is disabled](local-codex.md).

## Developing Spoke

- [Client and engine setup](build.md) and [the source tree](build.md#project-layout)
- [Native bindings](bindings.md), [provider adapters](../crates/sync/README.md) and [AI policy](../crates/ai/README.md)
- [Interface design](../DESIGN.md) and [mail client research](research.md)
- [Performance measurements](benchmark.md), [Android](android-benchmark.md) and [Windows](windows-benchmark.md)
- [Optional pixel service](open-service.md) and [paired device protocol](paired-device-api.md)

## Distribution

- [Provider registrations](registration.md) and [mobile sign-in checks](mobile-authorization.md)
- [Apple identity](../native/apple/Identity.md), [Android packaging](../native/android/README.md) and [Windows installation](windows-installation.md)
- [Security reporting](../SECURITY.md), [license](../LICENSE) and [third-party notices](notices.md)
