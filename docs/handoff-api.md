# Claude Code handoff

In a reply on Mac or Windows, choose **Hand off reply**. This works with Outlook, IMAP and POP3. Source builds also support Gmail with [training turned off](endpoints.md#gmail). Use a private Claude Code session connected to Anthropic. Spoke cannot inspect its settings.

1. Turn it on for this mailbox. Run the setup command once in an empty folder and start your own Claude Code session there. Disable other tools in that session.
2. Check the excerpts in **Preview**. Claude Code can send them to its provider, keep a local copy and use your plan or API credits.
3. Choose **Share once**, then **Copy request**. Paste the request into that session within five minutes. The code in the request permits one read of this preview. Keep it private.
4. Review the proposed text in Spoke. You can edit it or discard it. Only you can send the reply.

**Stop** cancels access before the first read. To disconnect, turn off the feature for that mailbox and run `claude mcp remove spoke` in the setup folder. Spoke never runs Claude Code or handles its sign-in credentials. See the [connector](../crates/handoff/README.md) for build and protocol details.

## Optional direct Gmail access

Spoke’s reply flow above needs no Google sign-in in Claude Code. For mailbox search outside Spoke, Google offers a [Gmail MCP server](https://developers.google.com/workspace/gmail/api/guides/configure-mcp-server). This gives the session access to read mail beyond a single preview. Spoke cannot limit or revoke that access. Keep it in a separate folder and session.

1. Follow Google’s setup for a separate AI-powered OAuth client. Use a web client and register `http://localhost:8732/callback`. Do not reuse Spoke’s client or credentials.
2. In a new folder, replace `CLIENT_ID` with that client’s ID. This example requests read-only mail access. Enter the secret only at the masked prompt. See [Claude Code’s OAuth settings](https://code.claude.com/docs/en/mcp#restrict-oauth-scopes).

```sh
claude mcp add-json --scope local gmail-read '{"type":"http","url":"https://gmailmcp.googleapis.com/mcp/v1","oauth":{"clientId":"CLIENT_ID","callbackPort":8732,"scopes":"https://www.googleapis.com/auth/gmail.readonly"}}' --client-secret
claude mcp login gmail-read
```

3. Check the permissions on Google’s screen. Cancel if it asks to modify or send email. A work or school administrator may restrict access.
4. To disconnect, run `claude mcp logout gmail-read` and `claude mcp remove --scope local gmail-read` in the same folder. Remove the grant from [Google Account connections](https://myaccount.google.com/connections).

## App interface

Every request is `{"op":"handoff","action":…}` and follows [bindings.md](bindings.md). The op exists on macOS, Windows and Linux. Other systems answer `invalid`.

## Commands

| action | Fields | Success data |
|---|---|---|
| setup | connector:String | {command:String}. `connector` is the absolute path of the bundled `spoke-handoff` program. The command is only text, for the user to copy and run once. It covers the folder where they run it. |
| consent | accountId, enabled:Bool | Status. Saves or withdraws the user's choice for one mailbox registration. No other command changes it, and it changes no other AI setting. |
| status | accountId | Status. Another account's handoff shows as `idle`. |
| preview | accountId, draftId, revision:Long, messageIds?:String[] | Preview. `revision` is the draft on screen, which must be saved. `messageIds` narrows what is shared. |
| approve | accountId, previewId:Long, confirmNoTraining?:Bool | Status. Opens the latest preview to a session for five minutes, and drops text from an earlier handoff. |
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

A Preview is {id:Long,target:Target,account:String,sender:String,recipients:String[],shared:Shared,messageIds:String[],omitted:Int,withheld:Int,readCode?:String}. Shared is {subject:String,messages:[{author:String,text:String}]} and holds all the mail content a session can receive. An author is "account owner" or "recipient N", counting through `recipients`. `messageIds` names the message behind each entry. `omitted` counts messages that stay in Spoke, and `withheld` counts lines left out because they look like credentials.

A Proposal is {proposalId:String,text:String,message:String,sourceIds:String[],revision:Long,expiresAt:Long}, the same shape as other suggestions. `text` is the whole body, with the draft's signature and quoted mail kept. `message` is only what the session wrote.

## Flow

1. Save `consent` for the selected mailbox. Show the `setup` command once.
2. In a reply, save the draft and call `preview` with its revision. Show the exact `shared` text, sender and recipients. Keep `readCode` in memory, separate from the display and out of logs.
3. When the user accepts, call `approve`. For a connected Gmail account require the training confirmation and include `confirmNoTraining: true` for that preview only. Allow **Copy request** only while waiting for the first read. The connected mailbox requires a fresh 22-character base64url code in `read_approved_context({code})`. Test fixtures omit the code. Ask for `status` about once a second while the phase is `waiting` or `read`. On macOS, hold a `ProcessInfo` activity meanwhile, or App Nap may delay the answer to the session.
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
| denied | Consent is off or the Gmail training confirmation is missing. |
| conflict | The draft is not saved at that revision or is in the outbox, or something changed since the preview. Start again with `preview`. |
| invalid | The draft has no valid recipient, a chosen message can't be shared, the conversation is too long to share, the new body is empty, or a shell could misread the connector path. |
| unavailable | For `preview`, nothing in the conversation may be shared. For `approve`, another handoff is open, here or in another copy of Spoke, or the private channel can't be opened. For `take` and `check`, there is no such text. |
| wrongAccount | The account is gone, or the preview belongs to another one. |
| cancelled | The handoff was ended while it was being approved. |

A preview works for one `approve`, even if that fails.

## In the engine

`handoff::Service` does nothing until the first preview, and opens the channel only in `approve`. Every read by a session, and every `preview`, `approve`, `take` and `check`, loads the saved records again. Call `Service::forget` after an account is removed or its AI choices change. The mailboxes may be locked at the time.
