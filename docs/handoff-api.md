# Claude Code handoff

Lets the user hand one sample conversation to a Claude Code session they run themselves, and review the text it returns. Spoke never starts Claude Code, signs in to it or sends mail. [crates/handoff](../crates/handoff/README.md) covers the connector, how to bundle it, and what the approval must say.

Every request is `{"op":"handoff","action":…}` and follows [bindings.md](bindings.md). The op exists on macOS, Windows and Linux. Other systems answer `invalid`.

## Commands

| action | Fields | Success data |
|---|---|---|
| setup | connector:String | {command:String}. `connector` is the absolute path of the bundled `spoke-handoff` program. The command is only text, for the user to copy and run once. It covers the folder where they run it. |
| consent | accountId, enabled:Bool | Status. Saves or withdraws the user's choice for one sample mailbox. No other command changes it, and it changes no other AI setting. |
| status | accountId | Status. Another account's handoff shows as `idle`. |
| preview | accountId, draftId, revision:Long, messageIds?:String[] | Preview. `revision` is the draft on screen, which must be saved. `messageIds` narrows what is shared. |
| approve | accountId, previewId:Long | Status. Opens the latest preview to a session for five minutes, and drops text from an earlier handoff. |
| take | accountId, draftId | Proposal. Asking again gives the same one. |
| check | accountId, proposalId, body:String | Draft. The saved draft with only `body` replaced and `revision` raised by one. It is not saved. |
| revoke | accountId | Status. Drops the preview, the approval and any returned text. Consent stays. |

A Status is {enabled:Bool,phase:String,read:Bool,expiresIn:Int,target:Target?}. `enabled` is the saved consent, `read` means a session has received the text, and `expiresIn` counts seconds. A Target is {accountId:String,threadId:String,draftId:String}.

| phase | Meaning |
|---|---|
| idle | Nothing is open for this account. |
| waiting | Approved. No session has read it yet. |
| read | A session has the text and may return one draft. |
| proposed | Returned text is ready for `take`. |
| revoked, expired | The user or the time limit ended it. |
| stale | A session asked after the account, conversation or draft had changed. |
| failed | The private channel broke, or a session made too many calls. |

A Preview is {id:Long,target:Target,account:String,sender:String,recipients:String[],shared:Shared,messageIds:String[],omitted:Int,withheld:Int}. Shared is {subject:String,messages:[{author:String,text:String}]} and holds all the mail content a session can receive. An author is "account owner" or "recipient N", counting through `recipients`. `messageIds` names the message behind each entry. `omitted` counts messages that stay in Spoke, and `withheld` counts lines left out because they look like credentials.

A Proposal is {proposalId:String,text:String,message:String,sourceIds:String[],revision:Long,expiresAt:Long}, the same shape as other suggestions. `text` is the whole body, with the draft's signature and quoted mail kept. `message` is only what the session wrote.

## Flow

1. In settings, the user turns it on for a sample account with `consent`. Show the `setup` command once.
2. In a reply, save the draft and call `preview` with its revision. Show everything in the preview.
3. When the user accepts, call `approve`. Then ask for `status` about once a second while the phase is `waiting` or `read`. On macOS, hold a `ProcessInfo` activity meanwhile, or App Nap may delay the answer to the session.
4. When the phase is `proposed`, call `take` and show the result beside the user's draft. Use `message` if the editor keeps the signature and quoted mail apart, otherwise `text`.
5. When the user accepts it, edited or not, call `check` with the complete new body. Apply the returned draft as an edit and save it with `save`.
6. Call `revoke` when the review closes, whether or not the text was used.

- Until text is back, any saved change to the account, conversation or draft ends the handoff. Keep the composer read-only and hold back autosave.
- Removing the account, or turning its local assistance on or off, ends the handoff at any point.
- During the review, the subject, attachments and schedule may change. Save them before `check`, which starts from the saved draft. A change to the recipients, the sender, the conversation or the body ends the review.
- Label the text as coming from the user's own Claude Code session, not as an in-app suggestion.
- If a handoff ends with `read` true, say that the session already has the conversation. Ending it does not take the text back.

## Errors

| Code | Meaning |
|---|---|
| denied | Consent is off for this account. |
| conflict | The draft is not saved at that revision or is in the outbox, or something changed since the preview. Start again with `preview`. |
| invalid | The draft has no valid recipient, a chosen message can't be shared, the conversation is too long to share, the new body is empty, or a shell could misread the connector path. |
| unavailable | For `consent`, this is a real mailbox. For `preview`, nothing in the conversation may be shared. For `approve`, another handoff is open, here or in another copy of Spoke, or the private channel can't be opened. For `take` and `check`, there is no such text. |
| wrongAccount | The account is gone, or the preview belongs to another one. |
| cancelled | The handoff was ended while it was being approved. |

A preview works for one `approve`, even if that fails.

## In the engine

`handoff::Service` does nothing until the first preview, and opens the channel only in `approve`. Every read by a session, and every `preview`, `approve`, `take` and `check`, loads the saved records again. Call `Service::forget` after an account is removed or its AI choices change. The mailboxes may be locked at the time.
