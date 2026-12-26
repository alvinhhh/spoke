# Spoke support

Spoke is in development. Use the two sample mailboxes to try it without an account. The [build guide](build.md) and [verification matrix](verification.md) identify available builds and remaining checks.

## Contact

For help or a reproducible bug, [search existing issues](https://github.com/alvinhhh/spoke/issues) or [open a public issue](https://github.com/alvinhhh/spoke/issues/new). Include the app version or commit, operating system, the steps using sample mail, what happened and what you expected.

**Public issues are visible to anyone.** Use fictional names and addresses. Omit logs, screenshots of real mail, service addresses, authentication links, access codes and keys. For account mix-ups, an unintended send or any exposure of private data, [report privately](../SECURITY.md).

## Sign-in

- The development build has no Google or Microsoft registration. If a provider is unavailable, pick **Try sample inbox**. The project owner handles [provider registration](registration.md). People using an official build should never need a developer console.
- For other services, check that the provider supports IMAP or POP3 over TLS and permits SMTP submission. Check both [server names, ports and encryption settings](mail-servers.md) against the provider’s instructions. Use an app password if required. Stop on certificate errors.
- An organization can restrict sign-in or require an administrator. Review any prompt from the provider with your administrator. Do not give support an authorization link, a password or a one-time code.

## Missing mail

1. Select All Mail, include all accounts and remove any saved search or label filters.
2. Search by sender or by a distinct word in the subject. A category never limits All Mail.
3. Check the account’s sync status. Older messages can still be downloading. Offline results include only what has reached the device. Refresh when connected. If authorization has expired, reconnect the **same** mailbox.
4. Do not remove an account as a first troubleshooting step. That can destroy a draft or edit that never reached the provider.

## Drafts, sends and reminders

Look in Drafts and Outbox on the device where you wrote the message. Keep any unsynced text before resolving a conflict. Compare the provider copy and the local one before choosing which to keep.

**Delivery uncertain** means the provider may have accepted the message. Check the sending account’s Sent folder and refresh before doing anything else. Sending a second copy can produce a duplicate. Undo Send works only while Spoke still holds the message.

Leave the device online and the app running for scheduled work. Mobile operating systems can defer background work. Reopen the app and sync before relying on the absence of a reply or reminder. [Background delivery limits](notifications.md)

## Optional features

- Suggestions can be disabled per account. When a model is unavailable, keep writing in the editor. Requests are never rerouted to another provider automatically.
- An image request can come from a scanner or a privacy proxy. It cannot establish who read a message. Revoke images from tracking history before removing the account that controls them. [Tracking controls](tracking.md)
- For local data removal, provider revocation and the limits of deletion, see [Privacy and data flows](privacy.md).

GitHub handles issues and private reports under its [privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).
