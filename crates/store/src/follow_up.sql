-- One undo receipt per draft. A dismissal stays hidden until sweep commits it
-- to reminders, even if the deadline passes while the mailbox is open.
CREATE TABLE IF NOT EXISTS follow_up_edits (
    draft TEXT PRIMARY KEY REFERENCES reminders(draft) ON DELETE CASCADE,
    parent TEXT NOT NULL, token TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL CHECK (kind IN ('dismiss','later')),
    old_due INTEGER NOT NULL, new_due INTEGER, until_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS follow_up_expiry ON follow_up_edits(until_at);

-- Keep the revision independent of receipt retention. Undoing an edit must
-- not make the original row revision valid again.
CREATE TABLE IF NOT EXISTS follow_up_versions (
    draft TEXT PRIMARY KEY REFERENCES reminders(draft) ON DELETE CASCADE,
    version TEXT NOT NULL
);

CREATE VIEW IF NOT EXISTS active_follow_ups AS
SELECT r.*, v.version FROM reminders r
LEFT JOIN follow_up_versions v ON v.draft=r.draft
WHERE r.state='active' AND NOT EXISTS (
    SELECT 1 FROM follow_up_edits e
    WHERE e.draft=r.draft AND e.parent=r.parent AND e.kind='dismiss'
);

-- A corrected Sent thread or timestamp still belongs to the same send.
-- An answer must survive undo, so it does not invalidate the receipt.
CREATE TRIGGER IF NOT EXISTS supersede_follow_up AFTER UPDATE OF parent,due,state ON reminders
WHEN old.parent<>new.parent OR old.due<>new.due
    OR (old.state<>new.state AND new.state='dismissed')
BEGIN
    -- A verified copy can already have moved the receipt to the new parent.
    DELETE FROM follow_up_edits WHERE draft=old.draft
        AND (parent<>new.parent OR old.due<>new.due OR new.state='dismissed');
    INSERT INTO follow_up_versions(draft,version) VALUES(new.draft,lower(hex(randomblob(16))))
    ON CONFLICT(draft) DO UPDATE SET version=excluded.version;
END;

-- Late Sent evidence can put a provisionally answered item back on the list.
-- Reject edits from before it disappeared, but keep any live undo receipt.
CREATE TRIGGER IF NOT EXISTS reopen_follow_up AFTER UPDATE OF state ON reminders
WHEN old.state='answered' AND new.state='active' AND old.parent=new.parent AND old.due=new.due
BEGIN
    INSERT INTO follow_up_versions(draft,version) VALUES(new.draft,lower(hex(randomblob(16))))
    ON CONFLICT(draft) DO UPDATE SET version=excluded.version;
END;
