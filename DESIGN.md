# Spoke interface

The inbox supports fast triage across work and personal mail. Sender, subject and receiving account remain identifiable before opening a conversation. Reading and replying use the same account context.

## Inbox

- Open the desktop inbox as one list. Keep the time, sender, account and subject aligned. On Mac, keep the time, sender and body on that same grid while reading. Use a short vertical mark for keyboard selection and a lighter background for hover. Use one row per conversation and a quiet day heading. Keep mailboxes in the Inbox menu. Open a thread in place and let Escape restore the list at its previous position. The reading pane is a user choice. Keep it resizable.
- On a phone open the latest message with earlier mail collapsed. Keep Compose and Reply within thumb reach and name the receiving account beside Reply in a unified inbox. On wider screens keep the list beside the reader. Reflow at large text sizes and preserve the system back gesture.
- An unread dot and a stronger sender weight mean unread. Keep accounts identifiable even at compact density. Mark a saved reply with Draft without exposing its text. Use tabular time digits. A star and attachment symbol stay separate from the sender.
- Use native controls and system type. Text, field hints and small metadata need at least 4.5 to 1 contrast. Target 44 pt for touch on Apple devices and 48 dp on Android. Retain keyboard focus indicators and assistive labels.

## Identity and color

The icon shows a letter emerging from an open envelope. Its deep red crease echoes the unread dot. Run `swift scripts/render-icon.swift` on a Mac to regenerate all sizes, the Android adaptive layers, the Windows icon, and the vector welcome mark from the same geometry.

Use the accent on unread mail, focus and selected actions. Show the account name in its own column so it remains recognizable without color. Keep the message text darkest, the preview one step quieter and the timestamp in tabular digits.

| Role | Apple light | Apple dark |
| --- | --- | --- |
| Window | #FFFEFC | #191A1B |
| Primary text | #202220 | #F6F6F2 |
| Secondary text | #686966 | #A6A8A7 |
| Inbox selection (Mac) | #EAE9E5 | #343737 |
| Selection background | #EEEBE5 | #303131 |
| Field background | #F4F3F0 | #252627 |
| Unread and focus | #B3402E | #FF9077 |
| Personal | #7F5433 | #E5BC94 |
| Flag | #B26E00 | #EEC069 |

Use native Material color roles on Android and theme resources on Windows. Keep each surface readable if the OS substitutes system colors. Use spacing and alignment before borders or elevation. Reserve a raised surface for an active menu, command list, transient result, or sheet. Keep native transitions short and respect reduced motion.

## Reading and writing

Keep a readable line length, visible sender address and date. Tapping a source opens its original message. The composer displays the full sending address before the user edits a reply. Show original opens the referenced message. If another message has arrived since, show the count beside the original. Proposals are reviewed separately, with a way back to the untouched draft.

Use the same verbs for actions and shortcuts. Distinguish draft saved, queued, submitting, submitted and delivery unconfirmed. Offer Undo only while an action remains reversible. Show offline or partial coverage next to search results. Explain where content goes and any billing implications before activating an external service.
