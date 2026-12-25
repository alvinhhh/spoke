# spoke-sync

Run the blocking client on a worker thread. The caller owns login, token refresh, storage, retries, account selection and send approval. Fallible calls return `spoke_sync::Result<T>` with fixed errors.

## Connect

- `Client::profile(provider: Provider, access_token: String) -> Result<Profile>` returns `Profile { id, email, name }` (strings). Gmail uses its primary address as the ID. Graph uses the directory ID and falls back to the user principal name if mail is absent. Bind the subject and tenant in the login layer.
- `Client::new_bound(account: Account, access_token: String, expected_profile_id: &str) -> Result<Client>` loads the profile for this token and requires the stored `Profile.id` as well as the address. Use it for every connection after login, because an address can be assigned to another mailbox. A difference returns `AccountMismatch` before any mail is requested. A Gmail ID is the address itself, so there the subject from the login layer has to prove the identity.
- `Client::new(account: Account, access_token: String) -> Result<Client>` checks the address only. Both reject sample accounts. The local account ID is opaque. Recreate the client on token rotation.
- Use Gmail `gmail.modify`. Graph needs delegated `Mail.ReadWrite`, `Mail.Send` and [User.Read for /me](https://learn.microsoft.com/en-us/graph/api/user-get?view=graph-rest-1.0). The client supports the public Gmail and global Graph endpoints.
- HTTP uses rustls, fixed HTTPS origins, no proxy, redirects or automatic retry, a 10-second connect timeout and a 90-second timeout for each response and each read of its body. Authorization is sensitive. Avoid logging URLs, headers, bodies, stored cursors, drafts and provider objects.
- `Client::with_transport(account, transport)` and `Client::with_transport_bound(account, transport, expected_profile_id)` support synthetic fixtures implementing `Transport::execute(Request) -> Result<Response>`. They do the same profile checks. The production HTTP implementation adds its own bearer header after destination validation.

## Read and checkpoint

```rust,ignore
let client = Client::new_bound(account, access_token, &profile_id)?;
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
- `client.changes(folder: &str, cursor: Option<&str>, next: Option<&str>, limit: u16) -> Result<Page>` continues [Gmail history](https://developers.google.com/workspace/gmail/api/guides/sync) or Graph delta. Gmail needs the anchored history ID. Graph can start from None. Save next separately from the previous cursor. Commit a new cursor only after the terminal page. On `Expired`, restart the affected stream and reconcile stale rows after a complete backfill. `NotFound` means that the folder itself is gone, so drop its stream and continue with the others. Keep cached mail on partial failure.
- Apply upserts by account and message ID. `Page.removed` identifies messages that could no longer be retrieved. Graph rechecks folder removals against the mailbox using [immutable IDs](https://learn.microsoft.com/en-us/graph/outlook-immutable-id) so moves within the mailbox remain upserts. Mail emptied from Deleted Items still answers to its ID. It counts as removed once it is in the hidden [recoverable items](https://learn.microsoft.com/en-us/graph/api/resources/mailfolder) or in a folder that no longer exists. Group by account and `Message.thread_id`.
- `Page.next` is opaque. Pass it back unchanged and keep it specific to the same account, operation, folder and query. A page that leads to itself returns `Protocol`.
- `client.search(query: &str, next: Option<&str>, limit: u16) -> Result<Page>` uses Gmail query syntax or Graph message search. `client.search_with_coverage(query, next, limit) -> Result<(Page, Coverage)>` also reports what is missing. `Coverage.limited` is set on the last page if Graph stopped at its [limit of 1,000 results](https://learn.microsoft.com/en-us/graph/search-query-parameter). Older matches are then left out, so suggest a narrower query. Provider-side indexing delays still apply.
- `client.message(id: &str) -> Result<Message>` loads raw MIME. Pages also load MIME, including attachments, sequentially. Request sizes clamp to 1–100 records. History records may affect many messages. Use smaller pages on constrained devices.

### Messages without content

- A message whose content cannot be used does not stop its page. This covers mail that is too large, that the provider refuses to deliver for good, or that is not readable as MIME. It arrives with headers, state and the label `spoke:body-unavailable` (`BODY_UNAVAILABLE`), but without body and attachments. Test for it with `body_unavailable(&message)`. `Coverage::of(&page)` counts these placeholders, and `is_complete()` is true if nothing is missing.
- Merge a placeholder into a stored copy. Update folder, labels and flags, and keep the stored body and files.
- Load missing content later with `client.message(id)`. A page keeps at most 96 MiB of content, and messages beyond that arrive as placeholders which complete this way. If `message` returns a placeholder as well, stop asking. Every attempt can download up to 56 MiB.
- `Offline`, `Server`, `RateLimited`, `Unauthorized`, `Forbidden`, `Conflict` and replies that make no sense still fail the page, and its cursor does not advance. A message is listed in `Page.removed` only if the message itself is missing, not if just its content is.
- `client.skip_failing_content() -> Client` also accepts a placeholder when content fails for an unknown reason while the headers load. Use it for one page that has failed several times although the client could connect, including failures with `Offline`. Do not use it by default, because it turns an outage into missing bodies.

## Change mail and sync drafts

- `client.mutate(id: &str, op: &Mutation) -> Result<()>` sets absolute states. Graph checks the destination before moving and merges category changes with an ETag. Gmail archive removes INBOX. Moving to a user label keeps other user labels. Gmail assigns sent and drafts itself. A move to `sent` therefore only restores mail that was sent, for example from the trash. Anything else returns `Unsupported`.
- `client.save_draft(draft: &Draft, parent: Option<&Message>, internet_id: &str, previous: Option<&RemoteDraft>) -> Result<RemoteDraft>` creates with None or edits a previously saved draft. Store `RemoteDraft { id, revision }` per account and local draft. `client.delete_draft(previous: &RemoteDraft) -> Result<()>` checks the same revision. Supply the parent of a reply for every version. Preserve both versions on `Conflict`.
- Draft writes are submitted once. `Unauthorized`, `Forbidden`, `RateLimited`, `Invalid`, `TooLarge` and `Unsupported` prove that nothing was saved. `Offline` and `Server` are retryable here. A write that fails while establishing the connection is reported as `Offline`. A transport may return `NotConnected` only when it knows the write never started. An ordinary disconnect after dispatch is ambiguous. The built-in HTTP client disables automatic retries and redirects. After `Ambiguous` the write may have arrived. Store that state and follow the steps below. Never repeat a creation blindly.
- [Gmail draft replacement](https://developers.google.com/workspace/gmail/api/guides/drafts) changes the underlying message ID. The client compares that ID before a replace or delete. Gmail has no conditional writes, so an edit made elsewhere between check and write is lost.
- Graph creates MIME drafts and checks the draft flag and ETag before PATCH or DELETE with If-Match. [PATCH](https://learn.microsoft.com/en-us/graph/api/message-update?view=graph-rest-1.0) updates text, subject, recipients and Message-ID. Changed attachments or reply headers return `Unsupported` so the local edit can be preserved. Exchange stores properties instead of the MIME it was given. The client therefore compares Bcc and Message-ID in the reply to a creation and corrects them once. If the hidden recipients cannot be confirmed, the result is `Ambiguous`. Verify conditional behavior with a test tenant before relying on concurrent writes.

### Recover a draft

- `client.find_draft(internet_id: &str) -> Result<Option<RemoteDraft>>` finds the draft with this Message-ID. `Conflict` means that there are several. `client.find_drafts(internet_id) -> Result<Vec<RemoteDraft>>` lists them.
- `client.refresh_draft(reference: &RemoteDraft) -> Result<Option<RemoteDraft>>` returns the current revision of a known draft. None means that it was sent, moved to the trash or deleted.
- `client.get_draft(reference: &RemoteDraft) -> Result<Draft>` loads exactly this revision with To, Cc, Bcc, text and files. A newer revision returns `Conflict`. Recipients without an address, damaged files, cloud links and attached Outlook items return `Unsupported` instead of an incomplete draft. Addresses come back without display names, separated by a comma and a space. The local ID, revision and schedule are left empty, and `thread_id` is set for replies only. Formatting, a sender alias and Reply-To are not part of `Draft`, so saving the result removes them.
- Before adopting a changed revision, use `client.draft_for_comparison(reference, parent)` with the original reply headers. It checks the sending address, reply chain and MIME structure. A different sender, a new Reply-To, an HTML alternative or an inline part that would be lost requires review. A provider can add formatting automatically, so a conflict does not prove another person edited the draft. A discarded reply keeps a fingerprint of the outgoing reply headers in the encrypted store until cleanup.
- `same_draft(a: &Draft, b: &Draft) -> bool` compares addresses, subject, text and files, but not display names, order, file types or trailing space. Use it instead of comparing fields or hashes, because a round trip through the provider can change display names, separators and file types.
- After an `Ambiguous` creation call `find_draft`, then `draft_for_comparison` and `same_draft`. If they match, store the reference. If not, keep both versions. If nothing is found, look again later. An empty search cannot authorize a new submission. Indexing can lag and another client may have sent the draft with a different Message-ID.
- After an `Ambiguous` or conflicting update call `refresh_draft` with the old reference. If it returns None, the draft may have been sent from another client. If `draft_for_comparison` and `same_draft` accept the content, store the new reference. If the content is still the version saved before, save again with the new reference. Anything else is an edit made elsewhere.
- An `Ambiguous` deletion can be repeated against the same revision. A changed draft must pass the same comparison before cleanup. A missing one counts as deleted.

## Send and reconcile

- `client.send(draft: &Draft, parent: Option<&Message>, internet_id: &str) -> Result<()>` submits the approved message once from the bound primary address. Supply a stable unique ID such as `uuid@spoke.invalid` for the send and its reconciliation, and a different one for the synced draft. Graph [keeps outgoing mail in Drafts](https://learn.microsoft.com/en-us/graph/outlook-things-to-know-about-send-mail) until it is handed over, so with a shared ID `find_draft` could return a message that is being sent. Supply the parent for reply headers. Gmail also needs a matching subject and thread for threading. The adapter never selects aliases or inserts a signature.
- Persist the sending state before submission. After `Ambiguous` or process interruption call `client.reconcile(internet_id: &str) -> Result<Option<String>>`. It returns the provider ID of a sent message with exactly this Message-ID. For Gmail it also compares the newest sent messages, which search may not show yet, and the header that keeps a replaced Message-ID. For Graph it looks beyond Sent Items if a rule moved the message. None is inconclusive because of indexing delays, deletion or header rewriting. Never automatically resend. An accepted submission does not prove delivery. Remove a matching synced draft separately after acceptance.
- There is no cross-device send lock here. The queue must handle duplicate suppression, confirmation of uncertain delivery, scheduling and recovery.

## MIME and limits

- `parse_mime(raw: &[u8]) -> Result<Message>` decodes MIME, prefers plain text and extracts text from HTML without fetching resources. Links show their destination. `html_to_text(html: &str) -> String` returns native display text, including literal angle brackets. Use a plain-text control only. Filenames and all message data remain untrusted.
- `outgoing(account: &Account, draft: &Draft, parent: Option<&Message>, internet_id: &str) -> Result<Vec<u8>>` serializes plain text, reply headers and attachments. Use standard base64 for attachment data and bare Internet IDs. Recipients support common ASCII addresses and display names separated by commas or semicolons. Groups, quoted local parts and internationalized addresses are unsupported.
- Limits are 36 MiB raw MIME, 512 attachments, 4 MiB and 100,000 tags per HTML part, 56 MiB per HTTP response and 96 MiB of content per page. The standalone HTML helper returns a size warning for excessive markup. Mail beyond a limit arrives without content. Graph submissions and draft writes cap the encoded request at 4 MiB. Large attachment upload sessions are unsupported. `get_draft` accepts 128 KiB of headers and 16 nested MIME levels.
- Errors are `Unauthorized`, `Forbidden`, `Offline`, `NotConnected`, `RateLimited { retry_after: u64 }` (seconds), `Expired`, `NotFound`, `Conflict`, `Invalid`, `TooLarge`, `Server`, `Protocol`, `Ambiguous`, `AccountMismatch` and `Unsupported`.

## Verification

Run `cargo test -p spoke-sync` for offline synthetic protocol and MIME fixtures. Live qualification requires authorized test accounts. Verify profile binding, folder discovery, multiple pages, expiration recovery, a move across two folder deltas, conflicting draft edits, attachments and a controlled send to a test recipient. Inspect the provider copy for the exact Message-ID, all Bcc recipients, reply threading and Sent reconciliation after delayed indexing. Empty Deleted Items, search for more than 1,000 matches, and interrupt a draft creation. Fixtures cannot show whether Gmail keeps a supplied Message-ID, which status Graph returns for damaged mail, or where a tenant keeps purged items. Test each target's TLS and worker integration separately.
