# Spoke support

[Build from source](build.md) · [Platform status](verification.md) · [Mail server settings](mail-servers.md)

## Contact

[Search issues](https://github.com/alvinhhh/spoke/issues) or [report a bug](https://github.com/alvinhhh/spoke/issues/new). Include the app version or commit, operating system, steps to reproduce, expected result and actual result.

**Public issues are visible to anyone.** Use fictional names and addresses. Omit logs, screenshots of real mail, service addresses, authentication links, access codes and keys. For account mix-ups, an unintended send or any exposure of private data, [report privately](../SECURITY.md).

## Sign-in

- On Android, if Google can’t select an account, choose **Add Google account**. Finish in Android Settings, return to Spoke and select **Sign in with Google**. If Google Play services is disabled or out of date, enable or update it first.
- Missing a Google or Microsoft button? The build needs the corresponding [provider registration](registration.md). Ask whoever built the app for a configured copy.
- For other services, check that the provider supports IMAP or POP3 over TLS and permits SMTP submission. Check both [server names, ports and encryption settings](mail-servers.md) against the provider’s instructions. Use an app password if required. Stop on certificate errors.
- For custom IMAP and POP3 accounts, Spoke uses the incoming app password for SMTP by default, even when the usernames differ. If outgoing mail needs a separate app password, select **Use a different password for sending** and enter it. **Connect** checks incoming access and SMTP sign-in without sending a message.
- An organization can restrict sign-in or require an administrator. Review any prompt from the provider with your administrator. Do not give support an authorization link, a password or a one-time code.

## Missing mail

Gmail imports recent mail first. If the import pauses, leave the account connected. Spoke resumes when the wait ends and the app can run. You can still search downloaded mail or open a different mailbox.

1. Select All Mail, include all accounts and remove any saved search or label filters.
2. Search by sender or by a distinct word in the subject. A category never limits All Mail.
3. Check the account’s sync status. Older messages can still be downloading. Offline results include only what has reached the device. Refresh when connected. If authorization has expired, reconnect the **same** mailbox.
4. Do not remove an account as a first troubleshooting step. That can destroy a draft or edit that never reached the provider.

## Drafts, sends and reminders

Open **Drafts** on the device where you wrote the message. If you already scheduled it, open **Outbox** and choose **Cancel and edit**. Once delivery starts, you can no longer recall it from Outbox.

If another window changed or removed the draft while you were editing, keep the editor open until your text is saved.

- On **Mac and iPhone**, choose **Save a copy** in the draft warning. If saving the copy was not confirmed, use **Retry saving the copy**.
- On **Windows**, Spoke tries to save your edits as a separate draft. If the copy changed or could not be saved, use **Save a new copy** when offered.
- On **Android**, choose **Copy to new draft**. If saving the copy was not confirmed, use **Retry**.

For a provider conflict, choose **Keep both** on Mac, iPhone and Windows or **Keep both versions** on Android. Compare them before discarding either one.

If the provider’s draft is missing, check the sending account’s **Sent** folder first. Someone may have sent or deleted the message elsewhere. Use **Upload again** to replace the missing copy with your local draft. On Windows, open the draft to find this action. Uploading does not send the message or rule out an earlier delivery. A send warning can remain after uploading; review the current draft before explicitly confirming a send.

If outgoing sign-in fails with mail in Outbox, reconnect the same mailbox. Check the SMTP server, username, port and encryption against the provider’s instructions, then enter the correct app password. Use the separate SMTP password option if required. Keep the queued messages in Outbox; do not remove the account or compose another copy to resolve the sign-in failure. After reconnecting, check Outbox for each message’s status. Successful sign-in does not confirm delivery.

**Delivery uncertain** means the provider may have accepted the message. Check the sending account’s **Sent** folder and refresh before doing anything else. Some SMTP services do not save a Sent copy, so an empty folder does not prove failure; check with the recipient if needed. Undo Send works only before sending starts.

To deliberately return an uncertain send to editing, open it in **Outbox**. On Mac or iPhone choose **Return to Drafts…**, then **Move to Drafts**. Choose **Edit again…** on Windows or **Edit it again** on Android. Confirm the warning only after checking for an earlier delivery. Returning to editing does not recall the message. Sending it again can deliver a second copy.

Leave the device online and the app running for scheduled work. On Mac you can switch to another app. If the Mac sleeps, Spoke checks for overdue mail when it wakes. Mobile operating systems can defer background work. Reopen the app and sync before relying on the absence of a reply or reminder. [Background delivery limits](notifications.md)

## Optional features

- Suggestions can be disabled per account. When a model is unavailable, keep writing in the editor. Requests are never rerouted to another provider automatically.
- An image request can come from a scanner or a privacy proxy. It cannot establish who read a message. Revoke images from tracking history before removing the account that controls them. [Tracking controls](tracking.md)
- For local data removal, provider revocation and the limits of deletion, see [Privacy and data flows](privacy.md).

GitHub handles issues and private reports under its [privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).
