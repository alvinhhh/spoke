# Spoke interface

The inbox supports fast triage across work and personal mail. Sender, subject and receiving account remain identifiable before opening a conversation. Reading and replying use the same account context.

## Sign-in

Start with one email field and Continue. Do the lookup on the device. For Gmail or Outlook, offer the matching sign-in button and wait for a click before giving the address to the provider. For a known IMAP service, show the server details. For custom domains, show the available Google and Microsoft sign-ins alongside Use IMAP or POP3. Go straight to server setup when that’s the only choice. Keep the address on Back and when switching methods.

Keep the first account in the main window. Focus the email field, look up settings locally and show the destination servers, usernames and encryption before requesting a password. Keep errors beside the controls that need attention. When a destination changes, clear the passwords.

## Inbox

- In All accounts, identify the mailbox that still has older pages. Keep the progress line stable between pages. Show a count of messages checked on a repeat pass. A single missing body belongs in that message and in search coverage, without a permanent sync indicator.
- On Mac, the default inbox is a single-line list grouped by day, with sender, account, subject and preview followed by attachments, star and time. Opening a conversation replaces the center list. Escape returns to the preserved scroll position and selection. The optional reading pane is resizable. The list and reader sit side by side at a center width of 728 pt or more and stack below that.
- Show mailbox and account navigation on the left and account-scoped contact history on the right. Both sidebars can be hidden. On Mac, mailbox labels occupy 184–220 pt and the contact sidebar 230–292 pt. In split view, the mailbox sidebar can become a 52 pt rail. Narrow windows keep a separate contact visibility setting. The Inbox menu selects inbox views. The Mailboxes menu remains available when the sidebar is hidden.
- Mac single-line rows are 40 pt high, or 27 pt with Compact rows enabled. Sender and subject use 13.5 pt system type, preview 12.5 pt, and time 12 pt with tabular digits. Unread senders are semibold and subjects medium. Read mail uses regular weight and a quieter text color. Account names remain visible without relying on color. Draft labels do not expose saved reply text.
- Mac rows use a neutral fill for selection. With keyboard focus, read messages have a 2 × 14 pt accent mark. Unread messages keep their dot and heavier type. Increased contrast shows the focus mark on unread messages too. Hover reveals a checkbox and the actions that fit without shifting the text. Done stays within one click of the selected conversation.
- On a phone, open the latest message with earlier mail collapsed. Keep Compose and Reply within thumb reach and name the receiving account beside Reply in a unified inbox. On wider screens keep the list beside the reader. Reflow at large text sizes and preserve the system back gesture.
- Phone rows show an unread dot, stronger sender text, account name, subject and preview. Stars, attachments and Draft stay separate from the sender. Windows uses native list selection and a separate 2 effective-pixel keyboard focus outline, with 14 effective-pixel row text, 13 for previews and 12 for metadata.
- Use native controls and system type. Text, field hints and small metadata need at least 4.5 to 1 contrast. Target 44 pt for touch on Apple devices and 48 dp on Android. Retain keyboard focus indicators and assistive labels.

On Mac, J/K move through conversations. Return opens a conversation from the list and replies to the sender in the reader. R also replies. The keyboard, Reply button and Commands open the same inline editor. A or Shift-R replies to all, F forwards and C composes. E marks a conversation Done, G then E opens Done, H snoozes, Z undoes and / searches. Command-K opens Commands, Command-B toggles the mailbox sidebar, Command-period toggles the contact sidebar and Shift-Command-M opens Mailboxes. In Settings → General, choose List or Reading pane. Compact rows and the shortcut bar are optional. The default is List with both options off.

## Roadmap

- **One-click unsubscribe.** Spoke recognizes unsubscribe links when sorting newsletters. Today those links open the sender’s page. Add **Unsubscribe** beside the sender when a valid DKIM signature covers both [one-click list headers](https://www.rfc-editor.org/rfc/rfc8058.html#section-3). Send the HTTPS request only after the user chooses it. Leave other lists on their existing link or email flow. Keep the message and report whether the list accepted the request.
- **Contact details from mail.** Pull names, workplaces and job titles from sender headers and email signatures on the device. In the contact sidebar, link each suggestion to the message it came from. Let people correct or dismiss individual fields. Keep corrections across syncs, ignore quoted signatures and keep contacts separate by mailbox.

- **Automatic updates.** Check GitHub for newer stable releases, skipping drafts and prereleases. Verify the publisher and package before installing. Use a signed Mac update, a signed Windows installer or portable update, and Android’s package installer for direct APKs. Leave App Store updates to Apple. Keep the encrypted mail cache, search index, drafts, pending sends and credentials in place. Test upgrades, interrupted installs and recovery with queued mail. Never run an unsigned download automatically.

## Color and contrast

Use the envelope’s red-orange for unread dots, active controls and keyboard focus. Select rows with a neutral fill. Keep stars amber and give each account a text label. Hover, selection and focus should be distinguishable even when the pointer and keyboard are on different rows.

The [Apple colors](native/apple/Spoke/Views/Appearance.swift) and [Windows brushes](native/windows/Desktop/Theme.cs) share these values.

| Role | Light | Dark |
| --- | --- | --- |
| Canvas | #FFFFFF | #202124 |
| Sidebar | #F7F7F8 | #18191C |
| Primary text | #202125 | #F4F4F5 |
| Accent | #B53C22 | #FFA38B |
| Unread dot | #E35333 | #FF8769 |
| Selected row | #EDEEF2 | #383A41 |

[Android](native/android/app/src/main/java/org/spoke/mail/Theme.kt) uses the same accent and canvas with Material color roles. Android and Windows follow the system contrast setting. Give keyboard focus its own outline or marker.

Use space to separate groups of controls. Reserve shadows for surfaces that sit above the message, such as the inline editor and command palette.

## Reading and writing

Show the sender’s formatting and ordinary graphics by default. Fit tables, headings and receipt amounts into the reading column even with large type. Keep image permissions separate from text formatting. Put exceptions in the receiving mailbox and one-time choices next to the message. Reveal blocked tracker details with the sender information.

On touch screens, Done follows the assigned swipe direction. Show the action while dragging and let the reader cancel by sliding back. Keep the screen edge free for Back, provide the same action to assistive technology and leave Undo available after filing.

Keep a readable line length, visible sender address and date. Tapping a source opens its original message. The composer displays the full sending address before the user edits a reply. Original opens the referenced message. If another message has arrived since, show the count beside the original. Proposals are reviewed separately, with a way back to the untouched draft.

Keep controls for reading the original with that message, above the reply. A file on the original stays separate from outgoing attachments. When the reader closes, return focus to the last field the sender used.

Show Cc and Bcc next to the recipient. Selecting either one opens the address fields and puts the cursor in the chosen field. Keep the original in view when the reply grows. On a keyboard, use Command-Shift-C or Command-Shift-B on Mac and Ctrl-Shift-C or Ctrl-Shift-B on Windows and Android.

For new messages in All accounts, choose the sender before writing. Keep replies on the receiving account. On Mac, iPhone and Windows, the arrow next to Send offers Send & Done. Android shows it in the reply toolbar. Keep the delivery time beside Schedule or above it in a narrow window. Let people change the time without canceling the message.

### Delivery

Close the editor once the outbox accepts a send. Keep the inbox usable while Undo is available and restore the exact draft on cancellation. Apply the device’s undo delay to new immediate sends, including Send & Done. Changing it must leave scheduled mail and existing tickets alone.

Keep read receipt requests separate from image tracking. Set both per mailbox. Entering or replacing a tracking service address leaves image tracking off until the user chooses it for that service.

### Feedback

Use the same verbs for actions and shortcuts. Distinguish draft saved, queued, submitting, submitted and delivery unconfirmed. Offer Undo only while an action remains reversible. Show offline or partial coverage next to search results. Explain where content goes and any billing implications before activating an external service.
