# Spoke support

Spoke is in development. Use the two sample mailboxes to try it without an account. The [build guide](build.md) and [verification matrix](verification.md) identify available builds and remaining checks.

## Contact

For help or a reproducible bug, [search existing issues](https://github.com/alvinhhh/spoke/issues) or [open a public issue](https://github.com/alvinhhh/spoke/issues/new). Include the app version or commit, operating system, the steps using sample mail, what happened and what you expected.

**Public issues are visible to anyone.** Use fictional names and addresses. Omit logs, screenshots of real mail, service addresses, authentication links, access codes and keys. For account mix-ups, an unintended send or any exposure of private data, [report privately](../SECURITY.md).

## Sign-in

- The development build has no Google or Microsoft registration. If a provider is unavailable, pick **Try sample inbox**. The project owner handles [provider registration](registration.md). People using an official build should never need a developer console.
- For other services, check that the provider supports IMAP or POP3 over TLS and permits SMTP submission. Check both [server names, ports and encryption settings](mail-servers.md) against the provider’s instructions. Use an app password if required. Stop on certificate errors.
- For custom IMAP and POP3 accounts, Spoke uses the incoming app password for SMTP by default, even when the usernames differ. If outgoing mail needs a separate app password, select **Use a different password for SMTP** and enter it. **Connect** checks incoming access and SMTP sign-in without sending a message.
- An organization can restrict sign-in or require an administrator. Review any prompt from the provider with your administrator. Do not give support an authorization link, a password or a one-time code.

## Missing mail

1. Select All Mail, include all accounts and remove any saved search or label filters.
2. Search by sender or by a distinct word in the subject. A category never limits All Mail.
3. Check the account’s sync status. Older messages can still be downloading. Offline results include only what has reached the device. Refresh when connected. If authorization has expired, reconnect the **same** mailbox.
4. Do not remove an account as a first troubleshooting step. That can destroy a draft or edit that never reached the provider.

## Drafts, sends and reminders

Open **Drafts** on the device where you wrote the message and select the draft to continue editing. If it is in **Outbox** and has not started sending, choose **Cancel send** on Mac or iPhone, **Edit message** on Windows, or **Stop and edit** on Android.

If another window changed or removed the draft while you were editing, keep the editor open until your text is saved.

- On **Mac and iPhone**, choose **Save a copy** in the draft warning. If saving the copy was not confirmed, use **Retry saving the copy**.
- On **Windows**, Spoke tries to save your edits as a separate draft. If the copy changed or could not be saved, use **Save a new copy** when offered.
- On **Android**, choose **Copy to new draft**. If saving the copy was not confirmed, use **Retry**.

For a provider conflict, choose **Keep both** on Mac, iPhone and Windows or **Keep both versions** on Android. Compare them before discarding either one.

If the provider’s draft is missing, check the sending account’s **Sent** folder first. Someone may have sent or deleted the message elsewhere. Use **Upload again** to replace the missing copy with your local draft. On Windows, open the draft to find this action. Uploading does not send the message or rule out an earlier delivery. A send warning can remain after uploading; review the current draft before explicitly confirming a send.

If outgoing sign-in fails with mail in Outbox, reconnect the same mailbox. Check the SMTP server, username, port and encryption against the provider’s instructions, then enter the correct app password. Use the separate SMTP password option if required. Keep the queued messages in Outbox; do not remove the account or compose another copy to resolve the sign-in failure. After reconnecting, check Outbox for each message’s status. Successful sign-in does not confirm delivery.

**Delivery uncertain** means the provider may have accepted the message. Check the sending account’s **Sent** folder and refresh before doing anything else. Some SMTP services do not save a Sent copy, so an empty folder does not prove failure; check with the recipient if needed. Undo Send works only before sending starts.

To deliberately return an uncertain send to editing, open it in **Outbox**. On Mac or iPhone choose **Return to Drafts…**, then **Move to Drafts**. Choose **Edit again…** on Windows or **Edit it again** on Android. Confirm the warning only after checking for an earlier delivery. Returning to editing does not recall the message. Sending it again can deliver a second copy.

Leave the device online and the app running for scheduled work. Mobile operating systems can defer background work. Reopen the app and sync before relying on the absence of a reply or reminder. [Background delivery limits](notifications.md)

## Optional features

- Suggestions can be disabled per account. When a model is unavailable, keep writing in the editor. Requests are never rerouted to another provider automatically.
- An image request can come from a scanner or a privacy proxy. It cannot establish who read a message. Revoke images from tracking history before removing the account that controls them. [Tracking controls](tracking.md)
- For local data removal, provider revocation and the limits of deletion, see [Privacy and data flows](privacy.md).

GitHub handles issues and private reports under its [privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).
