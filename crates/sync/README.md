# spoke-sync

Run the blocking client on a worker thread. The caller owns login, token refresh, storage, retries, account selection and send approval. Fallible calls return `spoke_sync::Result<T>` with fixed errors.

## Connect

- `Client::profile(provider: Provider, access_token: String) -> Result<Profile>` returns `Profile { id, email, name }` (strings). Gmail uses its primary address as the ID. Graph uses the directory ID and falls back to the user principal name if mail is absent. Bind the subject and tenant in the login layer.
- `Client::new(account: Account, access_token: String) -> Result<Client>` checks the profile against the primary address and rejects sample accounts. The local account ID is opaque. Recreate the client on token rotation.
- Use Gmail `gmail.modify`. Graph needs delegated `Mail.ReadWrite`, `Mail.Send` and [User.Read for /me](https://learn.microsoft.com/en-us/graph/api/user-get?view=graph-rest-1.0). The client supports the public Gmail and global Graph endpoints.
- HTTP uses rustls, fixed HTTPS origins, no proxy, redirects or automatic retry, a 10-second connect timeout and 90-second request timeout. Authorization is sensitive. Avoid logging URLs, headers, bodies, stored cursors, drafts and provider objects.
- `Client::with_transport(account, transport)` supports synthetic fixtures implementing `Transport::execute(Request) -> Result<Response>`. This path does the same profile check. The production HTTP implementation adds its own bearer header after destination validation.

## Read and checkpoint

```rust,ignore
let client = Client::new(account, access_token)?;
let mut next = None;
let cursor = loop {
    let page = client.backfill(folder, next.as_deref(), 25)?;
    // Commit the page and checkpoint together before loading more.
    store_page_and_checkpoint(folder, &page)?;
    next = page.next;
    if next.is_none() { break page.cursor; }
};
let first_update = client.changes(folder, cursor.as_deref(), None, 25)?;
```

- `client.folders() -> Result<Vec<Folder>>` returns `Folder { id, name }`. Folder keys are `inbox`, `archive`, `trash`, `sent`, `drafts`, `spam` or opaque IDs. Gmail user labels appear in `Message.labels`. Graph enumerates visible folders recursively, maps localized system folders by ID and uses categories as labels.
- `client.backfill(folder: &str, next: Option<&str>, limit: u16) -> Result<Page>` reads recent mail first. Gmail uses one account-wide stream including spam and trash. Pass `"all"`. The starting history ID is carried through the entire backfill. Graph uses a separate [initial delta](https://learn.microsoft.com/en-us/graph/delta-query-messages) for each folder, ordered by descending received date.
- `client.changes(folder: &str, cursor: Option<&str>, next: Option<&str>, limit: u16) -> Result<Page>` continues [Gmail history](https://developers.google.com/workspace/gmail/api/guides/sync) or Graph delta. Gmail needs the anchored history ID. Graph can start from None. Save next separately from the previous cursor. Commit a new cursor only after the terminal page. On `Expired`, restart the affected stream and reconcile stale rows after a complete backfill. Keep cached mail on partial failure.
- Apply upserts by account and message ID. `Page.removed` identifies messages that could no longer be retrieved. Graph rechecks folder removals against the mailbox using [immutable IDs](https://learn.microsoft.com/en-us/graph/outlook-immutable-id) so moves within the mailbox remain upserts. Group by account and `Message.thread_id`.
- `client.search(query: &str, next: Option<&str>, limit: u16) -> Result<Page>` uses Gmail query syntax or Graph message search. Keep pagination specific to the same account, operation, folder and query. Provider-side search and indexing limits still apply.
- `client.message(id: &str) -> Result<Message>` loads raw MIME. Pages also load MIME, including attachments, sequentially. Request sizes clamp to 1–100 records. History records may affect many messages. Use smaller pages on constrained devices.

## Change mail and sync drafts

- `client.mutate(id: &str, op: &Mutation) -> Result<()>` sets absolute states. Graph checks the destination before moving and merges category changes with an ETag. Gmail archive removes INBOX. Moving to a user label keeps other user labels. Gmail does not permit moving into sent or drafts.
- `client.save_draft(draft: &Draft, parent: Option<&Message>, internet_id: &str, previous: Option<&RemoteDraft>) -> Result<RemoteDraft>` creates with None or edits a previously saved draft. Store `RemoteDraft { id, revision }` per account and local draft. `client.delete_draft(previous: &RemoteDraft) -> Result<()>` checks the same revision. Preserve both versions on `Conflict`. Inspect remote state before repeating a draft creation after a disconnect.
- [Gmail draft replacement](https://developers.google.com/workspace/gmail/api/guides/drafts) changes the underlying message ID. The client compares that ID before a replace or delete. A concurrent change between check and write is still possible.
- Graph creates MIME drafts and checks the draft flag and ETag before PATCH or DELETE with If-Match. [PATCH](https://learn.microsoft.com/en-us/graph/api/message-update?view=graph-rest-1.0) updates text, subject, recipients and Message-ID. Changed attachments or reply headers return `Unsupported` so the local edit can be preserved. Verify conditional behavior with a test tenant before relying on concurrent writes.

## Send and reconcile

- `client.send(draft: &Draft, parent: Option<&Message>, internet_id: &str) -> Result<()>` submits the approved message once from the bound primary address. Supply a stable unique ID such as `uuid@spoke.invalid` throughout draft sync, send and reconciliation. Supply the parent for reply headers. Gmail also needs a matching subject and thread for threading. The adapter never selects aliases or inserts a signature.
- Persist the sending state before submission. After `Ambiguous` or process interruption call `client.reconcile(internet_id: &str) -> Result<Option<String>>`. It checks Sent metadata for the exact Message-ID and returns the provider ID when found. None is inconclusive because of indexing delays, moves, deletion or header rewriting. Never automatically resend. An accepted submission does not prove delivery. Remove a matching synced draft separately after acceptance.
- There is no cross-device send lock here. The queue must handle duplicate suppression, confirmation of uncertain delivery, scheduling and recovery.

## MIME and limits

- `parse_mime(raw: &[u8]) -> Result<Message>` decodes MIME, prefers plain text and extracts text from HTML without fetching resources. `html_to_text(html: &str) -> String` returns native display text, including literal angle brackets. Use a plain-text control only. Filenames and all message data remain untrusted.
- `outgoing(account: &Account, draft: &Draft, parent: Option<&Message>, internet_id: &str) -> Result<Vec<u8>>` serializes plain text, reply headers and attachments. Use standard base64 for attachment data and bare Internet IDs. Recipients support common ASCII addresses and display names separated by commas or semicolons. Groups, quoted local parts and internationalized addresses are unsupported.
- Limits are 36 MiB raw MIME, 512 attachments, 4 MiB per HTML part with at most 100,000 opening angle brackets, 56 MiB per HTTP response and 96 MiB of counted page content. The standalone HTML helper returns a size warning for excessive markup. Oversized MIME pages fail without advancing the cursor. Graph submissions and draft writes cap the encoded request at 4 MiB. Large attachment upload sessions are unsupported.
- Errors are `Unauthorized`, `Forbidden`, `Offline`, `RateLimited { retry_after: u64 }` (seconds), `Expired`, `NotFound`, `Conflict`, `Invalid`, `TooLarge`, `Server`, `Protocol`, `Ambiguous`, `AccountMismatch` and `Unsupported`.

## Verification

Run `cargo test -p spoke-sync` for offline synthetic protocol and MIME fixtures. Live qualification requires authorized test accounts. Verify profile binding, folder discovery, multiple pages, expiration recovery, a move across two folder deltas, conflicting draft edits, attachments and a controlled send to a test recipient. Inspect the provider copy for the exact Message-ID, reply threading and Sent reconciliation after delayed indexing. Test each target's TLS and worker integration separately.
