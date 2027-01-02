CREATE TABLE IF NOT EXISTS messages (
    rowid INTEGER PRIMARY KEY, uid TEXT NOT NULL UNIQUE, tid TEXT NOT NULL,
    sent_at INTEGER NOT NULL, internet_id TEXT NOT NULL,
    sender TEXT NOT NULL, subject TEXT NOT NULL, preview TEXT NOT NULL,
    folder TEXT NOT NULL, unread INTEGER NOT NULL, starred INTEGER NOT NULL,
    has_files INTEGER NOT NULL, labels TEXT NOT NULL, payload TEXT NOT NULL,
    preview_version INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS conversation ON messages(tid,sent_at DESC,uid DESC);
CREATE INDEX IF NOT EXISTS internet ON messages(internet_id);
CREATE INDEX IF NOT EXISTS mail_folder ON messages(folder,uid);
-- A missing original must not trigger a new formatting request on every open.
CREATE TABLE IF NOT EXISTS format_failures (
    uid TEXT PRIMARY KEY REFERENCES messages(uid) ON DELETE CASCADE ON UPDATE CASCADE,
    revision TEXT NOT NULL, version TEXT NOT NULL,
    reason TEXT NOT NULL CHECK(reason IN ('notFound','tooLarge','unavailable'))
);
-- Resolve full-text row IDs to conversations without loading each message
-- body. This index lives inside the same encrypted database as the mail.
CREATE INDEX IF NOT EXISTS message_filter ON messages(rowid,tid,sent_at,has_files,unread,starred,folder);
CREATE VIRTUAL TABLE IF NOT EXISTS search USING fts5(
    sender, recipients, subject, body, filename, tokenize='unicode61 remove_diacritics 2'
);
CREATE TABLE IF NOT EXISTS files (
    uid TEXT NOT NULL REFERENCES messages(uid) ON DELETE CASCADE,
    position INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY(uid,position)
);
-- Kept beside the file so older mail stores work without a foreground rewrite.
CREATE TABLE IF NOT EXISTS file_versions (
    uid TEXT NOT NULL, position INTEGER NOT NULL, version BLOB NOT NULL,
    PRIMARY KEY(uid,position),
    FOREIGN KEY(uid,position) REFERENCES files(uid,position) ON UPDATE CASCADE ON DELETE CASCADE
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS threads (
    tid TEXT PRIMARY KEY, newest INTEGER NOT NULL, sent_at INTEGER NOT NULL,
    total INTEGER NOT NULL, unread INTEGER NOT NULL, starred INTEGER NOT NULL,
    has_files INTEGER NOT NULL, inbox INTEGER NOT NULL, sent INTEGER NOT NULL,
    trash INTEGER NOT NULL, category TEXT NOT NULL, reason TEXT NOT NULL,
    snooze INTEGER NOT NULL DEFAULT 0, corrected TEXT
);
CREATE INDEX IF NOT EXISTS chronological ON threads(sent_at DESC,tid);
CREATE INDEX IF NOT EXISTS inbox_time ON threads(inbox,sent_at DESC,tid);
-- The sidebar asks for every group at once. Keep only unread rows here
-- so a count never needs to load the message or the rest of the thread.
CREATE INDEX IF NOT EXISTS unread_groups ON threads(inbox,snooze,category,corrected) WHERE unread=1;
CREATE TABLE IF NOT EXISTS drafts (
    id TEXT PRIMARY KEY, revision INTEGER NOT NULL, payload TEXT NOT NULL, updated INTEGER NOT NULL,
    remote TEXT, synced INTEGER DEFAULT 0, conflict INTEGER NOT NULL DEFAULT 0
);
-- A checked edit must not be replaced by an unversioned save.
CREATE TABLE IF NOT EXISTS draft_revision_guards (
    draft TEXT PRIMARY KEY REFERENCES drafts(id) ON DELETE CASCADE
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS outbox (
    id TEXT PRIMARY KEY, tid TEXT, subject TEXT NOT NULL, due INTEGER NOT NULL,
    state TEXT NOT NULL, internet_id TEXT NOT NULL UNIQUE, payload TEXT NOT NULL,
    created INTEGER NOT NULL, owner TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS due_outbox ON outbox(state,due);
CREATE TABLE IF NOT EXISTS reminders (
    draft TEXT PRIMARY KEY, tid TEXT NOT NULL, parent TEXT NOT NULL, sent_at INTEGER NOT NULL,
    due INTEGER NOT NULL, participants TEXT NOT NULL, state TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS replies ON reminders(tid,state);
CREATE TABLE IF NOT EXISTS changes (
    seq INTEGER PRIMARY KEY, receipt TEXT NOT NULL, tid TEXT NOT NULL, uid TEXT,
    operation TEXT, inverse TEXT NOT NULL, status TEXT NOT NULL, undone INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS pending_change ON changes(status,seq);
CREATE INDEX IF NOT EXISTS receipt ON changes(receipt,undone);
CREATE INDEX IF NOT EXISTS overlay ON changes(uid,status);
CREATE TABLE IF NOT EXISTS settings (k TEXT PRIMARY KEY, v TEXT NOT NULL);
PRAGMA user_version=1;
CREATE TABLE IF NOT EXISTS origins (
    id TEXT PRIMARY KEY, tid TEXT, sender TEXT NOT NULL, parent TEXT, created INTEGER NOT NULL
);
-- Only append. This file runs at every open, and older builds insert into the tables above by position.
CREATE TABLE IF NOT EXISTS attempts (
    internet_id TEXT PRIMARY KEY, draft TEXT NOT NULL, revision INTEGER NOT NULL,
    tid TEXT, participants TEXT NOT NULL, remind_at INTEGER,
    claim TEXT, started INTEGER, retry_at INTEGER NOT NULL DEFAULT 0,
    sent_at INTEGER, confirmed INTEGER NOT NULL DEFAULT 0, replied INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS draft_attempts ON attempts(draft,revision);
-- The user can delete a reply before Sent syncs or its timestamp is corrected.
-- For a reply without a parent header we only need the thread and latest time.
CREATE TABLE IF NOT EXISTS thread_reply_times (
    parent TEXT NOT NULL REFERENCES attempts(internet_id) ON DELETE CASCADE,
    tid TEXT NOT NULL, answered_at INTEGER NOT NULL,
    PRIMARY KEY(parent,tid)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS pending_follow_ups ON attempts(tid, internet_id)
    WHERE started IS NOT NULL AND remind_at IS NOT NULL AND confirmed=0 AND replied=0;
-- A dismissed or superseded reminder no longer needs provisional matches.
CREATE TRIGGER IF NOT EXISTS retire_thread_reply_times AFTER UPDATE OF parent,state ON reminders
WHEN old.parent<>new.parent OR new.state='dismissed'
BEGIN
    DELETE FROM thread_reply_times WHERE parent=old.parent;
END;
CREATE TRIGGER IF NOT EXISTS clear_thread_reply_times AFTER DELETE ON reminders
BEGIN
    DELETE FROM thread_reply_times WHERE parent=old.parent;
END;
-- A grant can disappear while the response to a submission is in flight.
-- Keep the approved From and content fingerprint after deleting the draft.
-- A recovered copy may use a new Message-ID or a different From.
CREATE TABLE IF NOT EXISTS attempt_content (
    internet_id TEXT PRIMARY KEY REFERENCES attempts(internet_id) ON DELETE CASCADE,
    sender TEXT NOT NULL, content TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS draft_copies (
    draft TEXT PRIMARY KEY, internet_id TEXT NOT NULL,
    claim TEXT, busy INTEGER NOT NULL DEFAULT 0, started INTEGER NOT NULL DEFAULT 0,
    doubt INTEGER NOT NULL DEFAULT 0, written TEXT NOT NULL DEFAULT '[]',
    tries INTEGER NOT NULL DEFAULT 0, retry_at INTEGER NOT NULL DEFAULT 0, rejected INTEGER
);
-- Verify a reply after discard without retaining its parent headers.
CREATE TABLE IF NOT EXISTS draft_links (
    draft TEXT PRIMARY KEY REFERENCES draft_copies(draft) ON UPDATE CASCADE ON DELETE CASCADE,
    stamp BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS retired (draft TEXT PRIMARY KEY);

-- Only the options actually enabled at discard may return on explicit Undo.
-- No service address, message or recipient is kept in this record.
CREATE TABLE IF NOT EXISTS discard_delivery (
    draft TEXT PRIMARY KEY REFERENCES retired(draft) ON DELETE CASCADE,
    pixel INTEGER NOT NULL, receipt INTEGER NOT NULL, discarded_at INTEGER NOT NULL,
    spoke_footer INTEGER
);
-- A discarded reply can be linked only while its original message remains
-- cached and still matches the recorded thread, sender and content.
CREATE TABLE IF NOT EXISTS discard_replies (
    draft TEXT PRIMARY KEY REFERENCES discard_delivery(draft) ON DELETE CASCADE,
    parent TEXT NOT NULL REFERENCES messages(uid) ON UPDATE CASCADE ON DELETE CASCADE,
    reply_all INTEGER NOT NULL, binding BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS discarded_parent ON discard_replies(parent);
DELETE FROM discard_delivery WHERE discarded_at NOT BETWEEN unixepoch()-86400 AND unixepoch();

-- Mail known before a cursor gap may have moved or been deleted. A message
-- remains searchable until the provider positively reports its removal.
CREATE TABLE IF NOT EXISTS recheck (
    uid TEXT PRIMARY KEY REFERENCES messages(uid) ON DELETE CASCADE,
    retry_after INTEGER NOT NULL DEFAULT 0,
    failures INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS recheck_due ON recheck(retry_after, uid);
-- A listing can prove an ID exists before even its headers are readable.
-- Keep only those IDs here until the first cached copy or confirmed removal.
CREATE TABLE IF NOT EXISTS deferred_reads (
    uid TEXT PRIMARY KEY NOT NULL,
    retry_after INTEGER NOT NULL DEFAULT 0,
    failures INTEGER NOT NULL DEFAULT 0,
    import_attempts INTEGER NOT NULL DEFAULT 0,
    arrival INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS deferred_reads_due ON deferred_reads(retry_after, uid);
CREATE INDEX IF NOT EXISTS reply_origins ON origins(tid,id);

-- Draft preferences and submission choices have different lifetimes.
CREATE TABLE IF NOT EXISTS tracking_choices (
    draft TEXT PRIMARY KEY REFERENCES origins(id) ON DELETE CASCADE,
    origin TEXT, receipt INTEGER NOT NULL, spoke_footer INTEGER
);
CREATE TABLE IF NOT EXISTS delivery_choices (
    internet_id TEXT PRIMARY KEY REFERENCES attempts(internet_id) ON DELETE CASCADE,
    origin TEXT, receipt INTEGER NOT NULL, spoke_footer INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS image_events (
    event TEXT PRIMARY KEY, internet_id TEXT NOT NULL UNIQUE, origin TEXT NOT NULL,
    capability TEXT, created INTEGER NOT NULL, expires INTEGER NOT NULL,
    first_load INTEGER, state TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS image_events_expiry ON image_events(expires);
CREATE TABLE IF NOT EXISTS image_activity (
    event TEXT PRIMARY KEY REFERENCES image_events(event) ON DELETE CASCADE,
    last_load INTEGER, checked_at INTEGER NOT NULL DEFAULT 0,
    recipient TEXT, recipient_count INTEGER, subject TEXT
);
-- Match the time as well as the event. Older apps can update last_load
-- without a source, and a delayed response can describe an earlier load.
CREATE TABLE IF NOT EXISTS image_load_source (
    event TEXT PRIMARY KEY REFERENCES image_activity(event) ON DELETE CASCADE,
    loaded_at INTEGER NOT NULL, source TEXT NOT NULL
);

-- Snapshot before another device can move the source. An existing copy
-- cannot prove that a later, unacknowledged move succeeded.
CREATE TABLE IF NOT EXISTS imap_intents (
    seq INTEGER PRIMARY KEY REFERENCES changes(seq) ON DELETE CASCADE,
    prior_copy INTEGER NOT NULL
);
-- The first possible destination UID, including folder and UIDVALIDITY.
-- A lost MOVE response must not transfer edits to mail that already existed.
CREATE TABLE IF NOT EXISTS imap_move_bounds (
    seq INTEGER PRIMARY KEY REFERENCES changes(seq) ON DELETE CASCADE,
    first_uid TEXT NOT NULL
);
-- Keep the range through crash recovery, but never across attempts.
CREATE TRIGGER IF NOT EXISTS clear_imap_move_bound AFTER UPDATE OF status ON changes
WHEN old.status IN ('applying','checking') AND new.status NOT IN ('applying','checking')
BEGIN
    DELETE FROM imap_move_bounds WHERE seq=new.seq;
END;
-- An acknowledged MOVE with no mapped UID, or a MOVE interrupted in flight.
-- Keep later edits attached to the old row until a complete pass can resolve it.
CREATE TABLE IF NOT EXISTS imap_moves (
    uid TEXT PRIMARY KEY, seq INTEGER NOT NULL UNIQUE REFERENCES changes(seq) ON DELETE CASCADE,
    destination TEXT NOT NULL, absent INTEGER NOT NULL, prior_copy INTEGER NOT NULL,
    passes INTEGER NOT NULL DEFAULT 0
);

-- What a reply has to say about the message it answers. That one can move or
-- disappear before the reply is sent, and its UID can then name another message.
CREATE TABLE IF NOT EXISTS reply_parents (
    draft TEXT PRIMARY KEY REFERENCES origins(id) ON DELETE CASCADE,
    internet_id TEXT NOT NULL, in_reply_to TEXT NOT NULL, ancestors TEXT NOT NULL
);

-- A reply and a reply-all are separate editing sessions. The content stamp
-- survives flag changes and server moves, but not a replacement message.
CREATE TABLE IF NOT EXISTS reply_targets (
    draft TEXT PRIMARY KEY REFERENCES reply_parents(draft) ON DELETE CASCADE,
    reply_all INTEGER NOT NULL, context BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS replies_to ON origins(tid,parent,sender);

-- A lost response to a sender change must not create a second draft.
CREATE TABLE IF NOT EXISTS sender_copies (
    source TEXT NOT NULL,
    revision INTEGER NOT NULL,
    copy TEXT NOT NULL REFERENCES origins(id) ON DELETE CASCADE,
    PRIMARY KEY(source,revision)
);

-- A surviving editor can recover a discarded draft as the same sender.
-- Never derive that identity from a request made by the editor.
CREATE TABLE IF NOT EXISTS retired_senders (
    draft TEXT PRIMARY KEY REFERENCES retired(draft) ON DELETE CASCADE, sender TEXT NOT NULL
);
-- Keep evidence of earlier submissions across recovery and sender changes,
-- even if the user subsequently discards the original or an intermediate
-- copy. Only the opaque draft IDs survive, like the IDs in retired.
CREATE TABLE IF NOT EXISTS draft_sources (
    copy TEXT NOT NULL, source TEXT NOT NULL, PRIMARY KEY(copy,source)
);
CREATE INDEX IF NOT EXISTS copied_drafts ON draft_sources(source,copy);

-- A definite refusal lets the user continue an edited draft. Keep the original
-- attempt for reconciliation in case stronger delivery evidence arrives later.
CREATE TABLE IF NOT EXISTS refused_replies (
    internet_id TEXT PRIMARY KEY REFERENCES attempts(internet_id) ON DELETE CASCADE,
    started INTEGER NOT NULL
);
CREATE VIEW IF NOT EXISTS reply_risks AS
SELECT a.draft FROM attempts a
WHERE a.sent_at IS NOT NULL OR NOT EXISTS (
    SELECT 1 FROM refused_replies r WHERE r.internet_id=a.internet_id AND r.started=a.started
);

CREATE VIEW IF NOT EXISTS copy_risks AS
SELECT draft FROM reply_risks UNION ALL
SELECT d.copy FROM draft_sources d JOIN reply_risks r ON r.draft=d.source;

-- Each trip through the outbox gets its own Undo target, even when the
-- draft, its revision and the send time are unchanged.
CREATE TABLE IF NOT EXISTS outbox_tickets (
    draft TEXT PRIMARY KEY REFERENCES outbox(id) ON DELETE CASCADE,
    ticket TEXT NOT NULL UNIQUE
);
-- Only an independently composed message is eligible for separate copies.
-- Retain the original ticket until every copy has its own submission record.
CREATE TABLE IF NOT EXISTS new_compositions (
    draft TEXT PRIMARY KEY REFERENCES origins(id) ON DELETE CASCADE
);
-- A stale or reopened editor must ask before exposing a previous separate
-- recipient list. Like retired, this survives discard and contains only IDs.
CREATE TABLE IF NOT EXISTS separate_intent (draft TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS separate_sends (
    draft TEXT PRIMARY KEY REFERENCES outbox(id) ON DELETE CASCADE,
    recipients INTEGER NOT NULL CHECK(recipients BETWEEN 2 AND 25)
);
-- One record per expanded group. The individual messages have different
-- recipients, so their fingerprints alone cannot identify a stale group draft.
CREATE TABLE IF NOT EXISTS separate_history (
    parent TEXT PRIMARY KEY REFERENCES retired(draft) ON DELETE CASCADE,
    content TEXT NOT NULL, spoke_footer INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS separate_copies (
    parent TEXT NOT NULL, ticket TEXT NOT NULL,
    draft TEXT NOT NULL UNIQUE, internet_id TEXT NOT NULL UNIQUE,
    PRIMARY KEY(parent,ticket,draft)
);
CREATE TRIGGER IF NOT EXISTS issue_outbox_ticket AFTER INSERT ON outbox
BEGIN
    INSERT INTO outbox_tickets(draft,ticket) VALUES(NEW.id,lower(hex(randomblob(16))))
    ON CONFLICT(draft) DO UPDATE SET ticket=excluded.ticket;
END;
INSERT INTO outbox_tickets(draft,ticket)
SELECT id,lower(hex(randomblob(16))) FROM outbox
WHERE state<>'submitted' AND NOT EXISTS (SELECT 1 FROM outbox_tickets WHERE draft=outbox.id);

-- Graph's immutable item ID survives a send and a move, even if the
-- provider rewrites Message-ID. Keep it across replacement uploads.
CREATE TABLE IF NOT EXISTS draft_copy_refs (
    internet_id TEXT PRIMARY KEY REFERENCES attempts(internet_id) ON DELETE CASCADE,
    sender TEXT NOT NULL, created INTEGER NOT NULL, remote TEXT
);
INSERT OR IGNORE INTO draft_copy_refs(internet_id,sender,created,remote)
    SELECT a.internet_id,o.sender,o.created,
        CASE WHEN s.internet_id=a.internet_id THEN d.remote END
    FROM attempts a JOIN origins o ON o.id=a.draft
    JOIN drafts d ON d.id=a.draft LEFT JOIN draft_copies s ON s.draft=a.draft
    WHERE a.revision<0 AND a.sent_at IS NULL;

-- Retrying advances the lease clock, never the start of the interval
-- in which a provider could have accepted this Message-ID.
CREATE TABLE IF NOT EXISTS delivery_windows (
    internet_id TEXT PRIMARY KEY REFERENCES attempts(internet_id) ON DELETE CASCADE,
    first_pickup INTEGER NOT NULL
);

-- A copy known to be a draft at the start of a successful save or
-- refresh cannot have been sent by another device before that check.
CREATE TABLE IF NOT EXISTS draft_checks (
    draft TEXT PRIMARY KEY REFERENCES draft_copies(draft) ON UPDATE CASCADE ON DELETE CASCADE,
    checked INTEGER NOT NULL
);

-- Provider history captured before an upload or submission. A local clock
-- cannot establish a lower bound on when Gmail accepted the message.
CREATE TABLE IF NOT EXISTS gmail_draft_history (
    draft TEXT PRIMARY KEY REFERENCES draft_copies(draft) ON UPDATE CASCADE ON DELETE CASCADE,
    cursor TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS gmail_send_history (
    internet_id TEXT PRIMARY KEY REFERENCES attempts(internet_id) ON DELETE CASCADE,
    cursor TEXT NOT NULL
);

-- Discard partial lookup evidence when a send leaves the queue.
CREATE TABLE IF NOT EXISTS delivery_checks (
    draft TEXT NOT NULL REFERENCES outbox(id) ON DELETE CASCADE,
    candidate TEXT NOT NULL REFERENCES attempts(internet_id) ON DELETE CASCADE,
    checked TEXT NOT NULL,
    PRIMARY KEY(draft,candidate)
);
CREATE TRIGGER IF NOT EXISTS retire_delivery_checks AFTER UPDATE OF state ON outbox
WHEN NEW.state='submitted'
BEGIN
    DELETE FROM delivery_checks WHERE draft=NEW.id;
END;

-- Keep the user's decision about each earlier copy separate from the
-- current send. A later positive sighting supersedes a missing-copy warning.
CREATE TABLE IF NOT EXISTS copy_reviews (
    draft TEXT NOT NULL REFERENCES origins(id) ON DELETE CASCADE,
    candidate TEXT NOT NULL REFERENCES attempts(internet_id) ON DELETE CASCADE,
    sent INTEGER NOT NULL, acknowledged INTEGER NOT NULL,
    PRIMARY KEY(draft,candidate)
);

-- Older versions retained the original sender of a discarded draft
-- separately. Restore its sender check even without a live origin row.
INSERT OR IGNORE INTO draft_copy_refs(internet_id,sender,created,remote)
    SELECT a.internet_id,r.sender,0,NULL
    FROM attempts a JOIN retired_senders r ON r.draft=a.draft
    WHERE a.revision<0 AND a.sent_at IS NULL;

-- The Sent copy of a verified provider draft can have a different
-- Message-ID. Use that ID only to match replies, never to approve a send.
CREATE TABLE IF NOT EXISTS reply_aliases (
    wire TEXT NOT NULL,
    internet_id TEXT NOT NULL REFERENCES attempts(internet_id) ON DELETE CASCADE,
    PRIMARY KEY (wire, internet_id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS reply_alias_attempt ON reply_aliases(internet_id);

-- A reply can precede its parent in sync, even under a different conversation ID.
CREATE TABLE IF NOT EXISTS reply_headers (
    wire TEXT NOT NULL,
    message_row INTEGER NOT NULL REFERENCES messages(rowid) ON DELETE CASCADE,
    PRIMARY KEY(wire, message_row)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS reply_header_message ON reply_headers(message_row);

-- Older clients also write messages. Keep their replies in the same index.
-- Long References chains get one fallback entry, then are checked in full
-- only when a reminder needs to be reconsidered.
CREATE VIEW IF NOT EXISTS cached_reply_headers AS
    SELECT m.rowid AS message_row, h.value AS wire FROM messages m CROSS JOIN json_tree(
        CASE WHEN json_valid(m.payload) THEN CASE
            WHEN json_array_length(m.payload,'$.references')>128 THEN '["*"]'
            ELSE json_extract(m.payload,'$.inReplyTo','$.references') END END
    ) h WHERE m.folder NOT IN ('drafts','sent','spam','trash') AND h.type='text'
        AND (h.value='*' OR (instr(h.value,'@')>1 AND length(CAST(h.value AS BLOB))<=998));
CREATE TRIGGER IF NOT EXISTS index_reply_header AFTER INSERT ON messages
BEGIN
    INSERT INTO reply_headers(message_row,wire)
        SELECT message_row,wire FROM cached_reply_headers WHERE message_row=NEW.rowid
        ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER IF NOT EXISTS replace_reply_header AFTER UPDATE OF payload,folder ON messages
BEGIN
    DELETE FROM reply_headers WHERE message_row=OLD.rowid;
    INSERT INTO reply_headers(message_row,wire)
        SELECT message_row,wire FROM cached_reply_headers WHERE message_row=NEW.rowid
        ON CONFLICT DO NOTHING;
END;

-- Returned by a successful submission or a provider lookup for this mailbox.
-- These identifiers are provider item keys, never untrusted MIME headers.
CREATE TABLE IF NOT EXISTS submission_items (
    uid TEXT NOT NULL,
    internet_id TEXT NOT NULL REFERENCES attempts(internet_id) ON DELETE CASCADE,
    PRIMARY KEY(uid, internet_id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS submission_attempt ON submission_items(internet_id);

-- A pre-upgrade Gmail draft and its Sent item have different provider
-- keys. Candidates here require a metadata read before they can answer
-- an existing reminder. There is no write or submission attached.
CREATE TABLE IF NOT EXISTS reply_header_checks (
    internet_id TEXT NOT NULL REFERENCES attempts(internet_id) ON DELETE CASCADE,
    uid TEXT NOT NULL REFERENCES messages(uid) ON DELETE CASCADE ON UPDATE CASCADE,
    retry_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(internet_id,uid)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS header_check_item ON reply_header_checks(uid);

-- A copy and its receipt commit together. An interrupted editor can ask
-- again, even after a restart. Once the draft is gone only opaque IDs remain.
CREATE TABLE IF NOT EXISTS draft_recoveries (
    request TEXT PRIMARY KEY, copy TEXT NOT NULL UNIQUE, stamp BLOB
) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS forget_recovery_content AFTER DELETE ON drafts
BEGIN
    UPDATE draft_recoveries SET stamp=NULL WHERE copy=OLD.id;
END;
-- A pending provider deletion retains a blank draft until it is acknowledged.
-- Later edits also make a recovery receipt unusable, even if undone.
CREATE TRIGGER IF NOT EXISTS forget_superseded_recovery AFTER UPDATE OF revision,conflict ON drafts
WHEN NEW.conflict=3 OR NEW.revision<>1
BEGIN
    UPDATE draft_recoveries SET stamp=NULL WHERE copy=OLD.id AND stamp IS NOT NULL;
END;

-- Keep the signatures that were defaults while each reply was being edited.
-- An empty blob marks a reply whose parent may be unavailable after recovery.
-- The discard receipt bounds retention even when the parent disappears.
CREATE TABLE IF NOT EXISTS reply_signatures (
    draft TEXT NOT NULL REFERENCES origins(id) ON DELETE CASCADE,
    stamp BLOB NOT NULL, PRIMARY KEY(draft,stamp)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS discarded_signatures (
    draft TEXT NOT NULL REFERENCES discard_delivery(draft) ON DELETE CASCADE,
    stamp BLOB NOT NULL, PRIMARY KEY(draft,stamp)
) WITHOUT ROWID;

-- Filing approval is limited to one trip through the outbox and its exact content revision.
CREATE TABLE IF NOT EXISTS outbox_filing (
    draft TEXT PRIMARY KEY REFERENCES outbox(id) ON DELETE CASCADE,
    internet_id TEXT NOT NULL REFERENCES attempts(internet_id) ON DELETE CASCADE,
    revision INTEGER NOT NULL, ticket TEXT NOT NULL, tid TEXT NOT NULL,
    sample INTEGER NOT NULL, receipt TEXT NOT NULL UNIQUE
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS outbox_filing_items (
    draft TEXT NOT NULL REFERENCES outbox_filing(draft) ON DELETE CASCADE,
    uid TEXT NOT NULL, internet_id TEXT NOT NULL,
    PRIMARY KEY(draft,uid)
) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS retire_outbox_filing AFTER UPDATE OF internet_id,state ON outbox
WHEN NEW.state='submitted' OR OLD.internet_id<>NEW.internet_id
BEGIN
    DELETE FROM outbox_filing WHERE draft=NEW.id;
END;
CREATE TRIGGER IF NOT EXISTS retire_edited_outbox_filing AFTER UPDATE OF revision,conflict ON drafts
WHEN NEW.revision<>OLD.revision OR NEW.conflict=3
BEGIN
    DELETE FROM outbox_filing WHERE draft=NEW.id;
END;

-- The inbox fetches queue summaries frequently. Keep the To line separate
-- from the serialized message, and only while it is in the outbox.
CREATE TABLE IF NOT EXISTS outbox_recipients (
    draft TEXT PRIMARY KEY REFERENCES outbox(id) ON DELETE CASCADE,
    recipient TEXT NOT NULL
) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS retire_outbox_recipient AFTER UPDATE OF state ON outbox
WHEN NEW.state='submitted'
BEGIN
    DELETE FROM outbox_recipients WHERE draft=NEW.id;
END;

-- Older clients did not save this field. Read each pending payload once.
-- The extra character tells the reader when to show an ellipsis.
INSERT INTO outbox_recipients(draft,recipient)
SELECT q.id, CASE WHEN json_valid(q.payload)
    THEN coalesce(substr(json_extract(q.payload,'$.to'),1,501),'') ELSE '' END
FROM outbox q WHERE q.state<>'submitted' AND NOT EXISTS (
    SELECT 1 FROM outbox_recipients r WHERE r.draft=q.id
);
