-- Later changes both the reminder and its attempts. Keep the original date
-- while the draft can still be queued, independently of the undo receipt.
CREATE TABLE IF NOT EXISTS reminder_schedule (
    parent TEXT PRIMARY KEY REFERENCES attempts(internet_id) ON DELETE CASCADE,
    original_due INTEGER NOT NULL
);
CREATE TRIGGER IF NOT EXISTS remember_reminder_schedule AFTER INSERT ON follow_up_edits
WHEN new.kind='later' AND EXISTS (
        SELECT 1 FROM drafts d JOIN attempts a ON a.draft=d.id
        WHERE d.id=new.draft AND d.conflict<>3 AND a.internet_id=new.parent
    )
    AND NOT EXISTS (SELECT 1 FROM reminder_schedule WHERE parent=new.parent)
BEGIN
    INSERT INTO reminder_schedule(parent,original_due) VALUES(new.parent,new.old_due);
END;
