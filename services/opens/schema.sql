-- D1 schema for the optional Spoke image-load Worker.
-- Holds only a digest, two load times, a coarse source category and an expiry.
-- WITHOUT ROWID keeps the digest as the only key. Every new registration
-- writes a row, its expiry index entry and one counter. A load writes two rows.
CREATE TABLE IF NOT EXISTS events (
  id BLOB PRIMARY KEY NOT NULL CHECK (length(id) = 32),
  first_load INTEGER,
  last_load INTEGER,
  last_source TEXT CHECK (last_source IN
    ('unknown', 'phone', 'tablet', 'computer', 'proxy', 'scanner', 'agent')),
  expires INTEGER NOT NULL
) WITHOUT ROWID;

-- Serves expiry cleanup.
CREATE INDEX IF NOT EXISTS events_expires ON events (expires);

-- Fixed UTC windows shared by all Worker instances. No personal or per-client keys.
-- Counters only advance for successful writes, in the same statement. Deleting an
-- image never gives back registration capacity. Replaying the schema retains totals.
CREATE TABLE IF NOT EXISTS allowance (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    minute INTEGER NOT NULL, registrations_minute INTEGER NOT NULL,
    hour INTEGER NOT NULL, registrations_hour INTEGER NOT NULL,
    load_hour INTEGER NOT NULL, initial INTEGER NOT NULL, repeated INTEGER NOT NULL
);
INSERT OR IGNORE INTO allowance VALUES (1,0,0,0,0,0,0,0);

-- A whole number of days separates registration and expiry, so both have the
-- same minute and hour boundaries. Never move a window backwards on clock skew.
CREATE TRIGGER IF NOT EXISTS registered_image AFTER INSERT ON events BEGIN
  UPDATE allowance SET
    registrations_minute = 1 + CASE WHEN NEW.expires / 60 > minute THEN 0 ELSE registrations_minute END,
    minute = max(minute, NEW.expires / 60),
    registrations_hour = 1 + CASE WHEN NEW.expires / 3600 > hour THEN 0 ELSE registrations_hour END,
    hour = max(hour, NEW.expires / 3600)
  WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS loaded_image AFTER UPDATE OF last_load ON events
WHEN NEW.last_load IS NOT NULL BEGIN
  UPDATE allowance SET
    initial = (OLD.last_load IS NULL) + CASE WHEN NEW.last_load / 3600 > load_hour THEN 0 ELSE initial END,
    repeated = (OLD.last_load IS NOT NULL) + CASE WHEN NEW.last_load / 3600 > load_hour THEN 0 ELSE repeated END,
    load_hour = max(load_hour, NEW.last_load / 3600)
  WHERE id = 1;
END;
