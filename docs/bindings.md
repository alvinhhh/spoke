# Native interface v1

Rust owns the state machine. Swift, Kotlin and C# own typed request and result values. Implementations encode a UTF-8 JSON envelope and decode it to typed structs. All keys use lower camel case, including IDs (accountId). Null and omitted optional fields have the same meaning. Times are signed 64-bit Unix seconds. The account ID plus thread ID is the row identity. IDs are opaque UTF-8 strings. Do not concatenate them.

The synchronous C primitives below run on workers only. Native async wrappers serialize local edits, keep refresh on a distinct queue, debounce searches and reject responses after a change of account, query or generation. Request IDs are positive integers, unique per handle until completion. Calling cancel is best effort. Drop stale responses even if work completed before cancellation. Never log payloads. Secrets are supplied directly by native credential stores. Close after outstanding calls finish. A call returning after close is discarded. Nothing in this library sends telemetry.

```c
uint64_t spoke_open(const char *directory, const char *key_base64);
char *spoke_call(uint64_t handle, uint64_t request_id, const char *json);
void spoke_cancel(uint64_t handle, uint64_t request_id);
void spoke_close(uint64_t handle);
void spoke_free(char *result);
```

Supply an absolute app-private directory and a device-specific 32-byte random key, standard padded base64. A zero handle means opening failed. Never replace a key on failure to open existing data. Strings are NUL-terminated, copied before return. Free each non-null returned string exactly once with spoke_free. The JNI class org.spoke.mail.Native (Kotlin object with external instance functions) provides open(String,String):Long, call(Long,Long,String):String, cancel(Long,Long) and close(Long). Library name spoke. Rust contains panic guards. Success is {"ok":true,"data":VALUE}. Failure is {"ok":false,"error":"code"}. Typical error codes are invalid, unavailable, conflict, uncertain, cancelled, wrongAccount, offline, unauthorized, unsent, storage, internal. Show functional messages, never raw diagnostics.

## Operations

All requests have an op field. Fields listed with ? are optional. A unit response is null. Model definitions are in ../crates/model/src/lib.rs. Use its field names converted to lower camel case. All arrays are non-null.

| op | Fields | Success data |
|---|---|---|
| accounts | | Account[] (empty shows login) |
| sample | | Account[] (idempotent, never real sends) |
| list | accountId?, view? (inbox, all, starred, sent, trash, snoozed, important, needsReply, waiting, newsletters, reminders), query?, limit? (1–200), offset? | Page below. Any nonempty search covers all mail. |
| thread | accountId, threadId | Message[] oldest first. Attachment data omitted as empty string. |
| attachment | accountId, messageId, index | Attachment with base64 data |
| mutate | keys:ThreadKey[], action:Mutation | Receipt below |
| snooze | keys:ThreadKey[], until | Receipt |
| undo | receipt:String | null |
| compose | accountId, threadId?, mode (new, reply, replyAll, forward) | Draft with unique ID, revision 0, correct sender account and signature |
| save | draft:Draft | persisted Draft. Increment revision on every edit before saving. Stale revisions are rejected. |
| drafts | accountId? | Draft[] |
| discard | accountId, draftId | null |
| queue | draft:Draft | Outbox item. Confirm explicitly. Sample sends are simulations. |
| outbox | accountId? | Outbox item[] |
| cancelSend | accountId, draftId | recovered Draft before pickup |
| tick | | null. Process local due work. |
| changes | since:Long | {version:Long,keys:ThreadKey[],reset:Bool} |
| remove | accountId, discardUnsent?:Bool | null, error unsent requires explicit confirmation. Then remove tokens. |
| connect | provider (gmail or graph), token:String, expectedId?:String | Account verified by profile. Token lives only in memory. |
| sync | accountId, token:String | {more:Bool,changed:Int} for one bounded page. |
| remoteSearch | accountId, token:String, query:String | {more:Bool,changed:Int}. Relist after merge. |
| setLocalAI | accountId, enabled:Bool | null. Only after consent. |
| suggest | accountId, threadId, instruction:String, draft:Draft | Suggestion below. Do not apply automatically. |
| summary | accountId, threadId | Suggestion |
| googleStart | clientId:String | {url:String,session:String} opens system browser on desktop |
| googleFinish | session:String | {accessToken:String,refreshToken:String,expiresAt:Long} waits for loopback on worker |
| googleRefresh | clientId:String, refreshToken:String | same token object |

A Page is {rows:Row[],more:Bool,incomplete:Bool,offline:Bool,version:Long}. A Row is {accountId:String,threadId:String,sender:String,subject:String,preview:String,at:Long,unread:Bool,starred:Bool,count:Int,hasAttachments:Bool,category:String,reason:String,folder:String}. A Receipt is {receipt:String,changed:Int}. An Outbox item is {accountId:String,draftId:String,subject:String,due:Long,state:String} where state is queued, sending, uncertain, failed or submitted. A Suggestion is {text:String,sourceIds:String[],revision:Long}. A Mutation is {"kind":"archive"}, {"kind":"trash"}, {"kind":"move","folder":"inbox"}, {"kind":"star","value":true}, {"kind":"read","value":true} or {"kind":"label","label":"Travel","value":true}.

For first-run smoke tests, use an isolated directory. Call sample, list(limit 2), thread, mutate(archive), undo, list, compose(reply), save, close and reopen, drafts. First row is work/quote, corrected price USD 650. Personal/renewal is in newsletters and searchable across accounts. Never pass real credentials into sample mode.

## Draft recovery and sending identity

Use `draftRows` with an optional accountId, limit and offset to get compact rows, with no body or attachment bytes. Use `openDraft` with accountId and draftId for the full editable draft. Resolve the sender with `identity` using accountId and draft. A `chooseSender` response requires an explicit authorized sender on a new compose call. Use `signature` with accountId and text to update future drafts.

`deliveryIssues` with accountId returns drafts with upload problems, uncertain sends and earlier sends for a draft that has been edited. A conflicting draft can be kept as an additional copy with `keepLocal`, or discarded locally with `discard`. Resolve both using accountId and draftId. `retryDraft` retries sync after a transient error.

Once the provider might have accepted a send, never offer undo. A negative Sent lookup is inconclusive. To return a specific unconfirmed message to editing, warn about duplicate delivery, then pass accountId, draftId, internetId and confirmed=true to `abandon` after explicit confirmation. A later Sent match can still appear as an earlier send. The `submitted` state covers acceptance by the provider or a confirmed match. It does not guarantee receipt.
