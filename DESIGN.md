# Spoke interface

The inbox supports fast triage across work and personal mail. Sender, subject and receiving account remain identifiable before opening a conversation. Reading and replying use the same account context.

## Sign-in

Show the app icon, Spoke and the sign-in methods available in the build. Google and Microsoft each get a button with the provider’s mark. Other email account leads to IMAP or POP3 and SMTP. When it is the only option, label it IMAP or POP3.

Keep the first account in the main window. Focus the email field, look up settings locally and show the destination servers, usernames and encryption before requesting a password. Keep errors beside the controls that need attention. When a destination changes, clear the passwords.

## Inbox

- On Mac, the default inbox is a single-line list grouped by day, with sender, account, subject and preview followed by attachments, star and time. Opening a conversation replaces the center list; Escape returns to the preserved scroll position and selection. The optional reading pane is resizable: list and reader sit side by side at a center width of 728 pt or more and stack below that.
- Show mailbox and account navigation on the left and account-scoped contact history on the right. Both sidebars can be hidden. On Mac, mailbox labels occupy 184–220 pt and the contact sidebar 230–292 pt. In split view, the mailbox sidebar can become a 52 pt rail; narrow windows keep a separate contact visibility setting. The Inbox menu selects inbox views; the Mailboxes menu remains available when the sidebar is hidden.
- Mac single-line rows are 40 pt high, or 27 pt with Compact rows enabled. Sender and subject use 13.5 pt system type, preview 12.5 pt, and time 12 pt with tabular digits. Unread senders are semibold and subjects medium; read mail uses regular weight and a quieter text color. Account names remain visible without relying on color. Draft labels do not expose saved reply text.
- Mac single-line selection uses a pale teal fill with an 8 pt corner radius and a 3 × 16 pt teal mark when the selected row has keyboard focus. Hover uses system label color at 5.5% opacity. Hover reveals a leading checkbox and trailing read, star, snooze and Done actions when they fit, replacing the time and accessory icons without moving the sender or subject. Split-list rows use a 9 pt radius and distinct hover, press, selection, selected-hover and selected-press colors.
- On a phone open the latest message with earlier mail collapsed. Keep Compose and Reply within thumb reach and name the receiving account beside Reply in a unified inbox. On wider screens keep the list beside the reader. Reflow at large text sizes and preserve the system back gesture.
- Phone rows show an unread dot, stronger sender text, account name, subject and preview. Stars, attachments and Draft stay separate from the sender. Windows uses native list selection and a separate 2 effective-pixel keyboard focus outline, with 14 effective-pixel row text, 13 for previews and 12 for metadata.
- Use native controls and system type. Text, field hints and small metadata need at least 4.5 to 1 contrast. Target 44 pt for touch on Apple devices and 48 dp on Android. Retain keyboard focus indicators and assistive labels.

On Mac, J/K move through conversations. Return opens a conversation from the list and replies to the sender in the reader. R also replies. The keyboard, Reply button and Commands open the same inline editor. A or Shift-R replies to all, F forwards and C composes. E marks a conversation Done, G then E opens Done, H snoozes, Z undoes and / searches. Command-K opens Commands, Command-B toggles the mailbox sidebar, Command-period toggles the contact sidebar and Shift-Command-M opens Mailboxes. View options controls Compact rows, Reading pane and Shortcut bar. All default off.

## Identity and color

The icon shows a letter emerging from an open envelope.

Use teal for accent actions and focus, pale teal for selection, cool neutral surfaces and amber for stars. Unread state also uses text weight. Keep previews quieter than subjects and timestamps in tabular digits.

| Role | Apple light | Apple dark |
| --- | --- | --- |
| Window | #FFFFFF | #16191D |
| Sidebar | #F6F8FA | #1C2025 |
| Primary text | #202630 | #F1F4F7 |
| Read mail | #3D4854 | #D0D7DD |
| Secondary text | #626D79 | #A6B1BC |
| Timestamp | #576574 | #B5C0CA |
| Accent and focus | #12665F | #87D8C9 |
| Selection background | #E4F1EF | #203F3E |
| Split-row hover | #F3F5F7 | #22282E |
| Split-row press | #E7ECF0 | #303840 |
| Split-row selected hover | #DAEBE8 | #284946 |
| Split-row selected press | #CEE3DF | #315651 |
| Field background | #EFF3F6 | #252B31 |
| Work | #3C646E | #9ACCD2 |
| Personal | #65597C | #C9BCE7 |
| Star | #B47610 | #EEC069 |

Android uses Material roles with accent #12665F / #8BD4CB, surface #FFFFFF / #12171D and primary text #202630 / #E5EAF0 in light / dark mode. System contrast settings select higher-contrast palettes. Windows theme resources use accent #12665F / #74D4C8, canvas #FFFFFF / #15191F, sidebar #F6F8FA / #1B2129 and selection #E4F1EF / #203B3B. Windows High Contrast uses system window, text and highlight colors.

Use spacing and alignment before borders or elevation. Reserve a raised surface for an active menu, command list, transient result, or sheet. Mac split-row color transitions take 140 ms, or 60 ms when pressed; reduced motion disables them.

## Reading and writing

Keep a readable line length, visible sender address and date. Tapping a source opens its original message. The composer displays the full sending address before the user edits a reply. Show original opens the referenced message. If another message has arrived since, show the count beside the original. Proposals are reviewed separately, with a way back to the untouched draft.

Use the same verbs for actions and shortcuts. Distinguish draft saved, queued, submitting, submitted and delivery unconfirmed. Offer Undo only while an action remains reversible. Show offline or partial coverage next to search results. Explain where content goes and any billing implications before activating an external service.
