# Spoke

[Gallery](gallery.md) · [Build and test](build.md) · [Platform status](verification.md) · [Support](support.md)

## Mail

- [Connect a mailbox](build.md#connect-a-mailbox)
- [Test mail delivery](build.md#test-mail-delivery)
- [IMAP, POP3 and SMTP settings](mail-servers.md)
- [Automatic labels and sender cleanup](rules.md)
- [Reusable snippets](snippets.md)
- [Reminders and background delivery](notifications.md)
- [Tracking pixels and receipt requests](tracking.md)
- [Mail storage and data use](privacy.md)

## Writing tools

Enable writing tools separately for each mailbox. Templates, summaries and search work offline. You can edit a suggested reply before adding it to a draft.

[On-device drafting](device-model.md) uses Apple Intelligence on supported Apple devices, Phi Silica on eligible Windows PCs with the MSIX installed, or a local model in the optional Android build.

Use [Ollama, LM Studio or another local server](endpoints.md#use-a-local-model) with forwarding off. For Outlook, IMAP and POP3, you can also [add a cloud provider](endpoints.md#use-a-cloud-provider). Each request shows the destination and text before you approve it.

With Outlook, IMAP or POP3 on Mac and Windows, use an eligible [ChatGPT plan](chatgpt-api.md) or [hand a reply to Claude Code](handoff-api.md). On iOS and Android, draft a reply for those accounts with a [paired computer](pairing.md). [Local Codex](local-codex.md) is disabled.

## Development

- [Build instructions](build.md) and [source tree](build.md#project-layout)
- [Native bindings](bindings.md), [provider adapters](../crates/sync/README.md) and [AI policy](../crates/ai/README.md)
- [Interface design](../DESIGN.md) and [mail client research](research.md)
- [Performance measurements](benchmark.md), [Android](android-benchmark.md) and [Windows](windows-benchmark.md)
- [Optional pixel service](open-service.md) and [paired device protocol](paired-device-api.md)

## Distribution

- [Provider registrations](registration.md) and [mobile sign-in checks](mobile-authorization.md)
- [Apple identity](../native/apple/Identity.md), [Android packaging](../native/android/README.md) and [Windows installation](windows-installation.md)
- [Security reporting](../SECURITY.md), [license](../LICENSE) and [third-party notices](notices.md)
