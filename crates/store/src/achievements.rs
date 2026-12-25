//! Optional local inbox history. A filtered list, a sync gap, a snooze,
//! or an account that started empty is never evidence of a cleared inbox.
use super::*;
use serde::{Deserialize, Serialize};

const KEY: &str = "inboxMilestones";
const FRESH_FOR: i64 = 15 * 60;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AchievementAction {
    Status,
    Enable,
    Disable,
    Reset,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq)]
struct Days {
    last: Option<i64>,
    days: u32,
    streak: u32,
    best: u32,
}

impl Days {
    fn add(&mut self, day: i64) -> bool {
        if self.last.is_some_and(|last| day <= last) {
            return false;
        }
        self.streak = if self.last == Some(day - 1) {
            self.streak.saturating_add(1)
        } else {
            1
        };
        self.best = self.best.max(self.streak);
        self.days = self.days.saturating_add(1);
        self.last = Some(day);
        true
    }
}

#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Eq)]
struct History {
    enabled: bool,
    // Local time zone most recently supplied by the host. Do not guess UTC
    // for older installations that never opened the settings screen.
    #[serde(default)]
    offset_minutes: Option<i32>,
    // Only the receipt for the final step is needed to support undo.
    candidate: Option<String>,
    last_award: Option<(String, Days)>,
    stats: Days,
}

#[derive(Serialize)]
pub struct Milestone {
    pub days: u32,
    pub earned: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Achievements {
    pub enabled: bool,
    pub complete: bool,
    pub inbox_count: u64,
    pub days: u32,
    pub streak: u32,
    pub best: u32,
    pub today: bool,
    pub milestones: Vec<Milestone>,
}

fn history(db: &Connection, sample: bool) -> Result<History> {
    let saved = db
        .prepare_cached("SELECT v FROM settings WHERE k=?1")?
        .query_row([KEY], |r| r.get::<_, String>(0))
        .optional()?;
    // A damaged preference cannot enable collection or prevent triage.
    Ok(match saved {
        Some(raw) => serde_json::from_str(&raw).unwrap_or_default(),
        None => History {
            enabled: sample,
            ..History::default()
        },
    })
}

fn persist(db: &Connection, state: &History) -> Result<()> {
    db.prepare_cached("INSERT OR REPLACE INTO settings(k,v) VALUES(?1,?2)")?
        .execute(params![KEY, json(state)?])?;
    Ok(())
}

fn any_inbox(db: &Connection) -> Result<bool> {
    Ok(db
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM threads WHERE inbox=1)")?
        .query_row([], |r| r.get(0))?)
}

pub(super) fn cleared(db: &Connection, sample: bool, receipt: &str) -> Result<()> {
    if any_inbox(db)? {
        return Ok(());
    }
    let mut h = history(db, sample)?;
    if h.enabled {
        h.candidate = Some(receipt.to_owned());
        persist(db, &h)?;
    }
    Ok(())
}

pub(super) fn reversed(db: &Connection, sample: bool, receipt: &str) -> Result<()> {
    let mut h = history(db, sample)?;
    let old = h.clone();
    if h.candidate.as_deref() == Some(receipt) {
        h.candidate = None;
    }
    if h.last_award.as_ref().is_some_and(|(id, _)| id == receipt)
        && any_inbox(db)?
        && let Some((_, previous)) = h.last_award.take()
    {
        h.stats = previous;
    }
    if h != old {
        persist(db, &h)?;
    }
    Ok(())
}

/// Incoming mail after a locally cleared inbox ends the pending candidacy,
/// even if the new message is later removed on another device.
pub(super) fn received(db: &Connection, sample: bool) -> Result<()> {
    let mut h = history(db, sample)?;
    if h.candidate.is_some() && any_inbox(db)? {
        h.candidate = None;
        persist(db, &h)?;
    }
    Ok(())
}

impl Mailbox {
    /// Award at the confirmed transition, even when the settings sheet stays
    /// closed until a different day. No count query on ordinary refreshes.
    pub fn record_clearance(&self, now: i64) -> Result<()> {
        let h = history(&self.db, self.account.sample)?;
        if h.enabled
            && h.candidate.is_some()
            && let Some(offset) = h.offset_minutes
            && (-720..=840).contains(&offset)
        {
            self.achievements(AchievementAction::Status, now, offset)?;
        }
        Ok(())
    }

    /// Derive progress from local state and the host clock. Only an
    /// acknowledged local change can qualify. Keep aggregate counts, never
    /// send them to a server, and do not keep a history of message IDs.
    pub fn achievements(
        &self,
        action: AchievementAction,
        now: i64,
        offset_minutes: i32,
    ) -> Result<Achievements> {
        if !(-720..=840).contains(&offset_minutes) {
            return Err(Error::Invalid);
        }
        let day = now
            .saturating_add(i64::from(offset_minutes) * 60)
            .div_euclid(86_400);
        let tx = self.db.unchecked_transaction()?;
        let mut h = history(&tx, self.account.sample)?;
        let old = h.clone();
        let was_reset = matches!(action, AchievementAction::Reset);
        match action {
            AchievementAction::Enable => h.enabled = true,
            AchievementAction::Disable => {
                h.enabled = false;
                h.candidate = None;
            }
            AchievementAction::Reset => h = History::default(),
            AchievementAction::Status => {}
        }
        h.offset_minutes = h.enabled.then_some(offset_minutes);
        let inbox_count = tx
            .prepare_cached("SELECT count(*) FROM threads WHERE inbox=1")?
            .query_row([], |r| r.get::<_, i64>(0))?
            .unsigned_abs();
        let (incomplete, offline) = self.status()?;
        let fresh = self.account.sample
            || self
                .get::<i64>("lastFullRefresh")?
                .is_some_and(|time| (0..=FRESH_FOR).contains(&now.saturating_sub(time)));
        let (pending, failed) = self.pending_counts()?;
        let complete = !incomplete
            && !offline
            && fresh
            && pending == 0
            && failed == 0
            && !self.get::<bool>("loginRequired")?.unwrap_or(false)
            && self.get::<i64>("retryAfter")?.unwrap_or(0) <= now;
        if inbox_count != 0 || failed > 0 {
            h.candidate = None;
        }
        if h.enabled
            && complete
            && let Some(receipt) = h.candidate.take()
        {
            let previous = h.stats;
            if h.stats.add(day) {
                h.last_award = Some((receipt, previous));
            }
        }
        if h != old || was_reset {
            persist(&tx, &h)?;
        }
        tx.commit()?;
        let stats = h.stats;
        let streak = if stats.last.is_some_and(|last| day > last.saturating_add(1)) {
            0
        } else {
            stats.streak
        };
        Ok(Achievements {
            enabled: h.enabled,
            complete,
            inbox_count,
            days: stats.days,
            streak,
            best: stats.best,
            today: stats.last == Some(day),
            milestones: [1, 3, 7, 30, 100]
                .into_iter()
                .map(|days| Milestone {
                    days,
                    earned: stats.best >= days,
                })
                .collect(),
        })
    }
}
