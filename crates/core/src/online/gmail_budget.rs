//! Gmail allows 6,000 units per user per project per minute. Keep 1,200
//! for sending, user actions, online search and opening uncached mail.
//! https://developers.google.com/workspace/gmail/api/reference/quota
use super::*;
use spoke_model::Page;

const KEY: &str = "gmailReads";
const ALLOWANCE: usize = 4_800;
const WINDOW: i64 = 60;
// Includes the listing or history call, profile and first-page anchor.
const PAGE: usize = 8;
const RAW: usize = 60;
const METADATA: usize = 20;

/// Store only the completion time and cost of each page, per mailbox. The
/// online lease serializes reads without holding the store during network I/O.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Reads(Vec<(i64, usize)>);

impl Reads {
    pub(super) fn load(mailbox: &Mailbox, clock: i64) -> Result<Self> {
        let mut reads = mailbox.get::<Self>(KEY)?.unwrap_or_default();
        reads
            .0
            .retain(|&(at, _)| (0..WINDOW).contains(&clock.saturating_sub(at)));
        Ok(reads)
    }

    /// Wait until a whole page can finish even if every raw read needs a
    /// metadata fallback. An early retry must not extend the pause.
    pub(super) fn resume_at(&self, limit: u16) -> Option<i64> {
        let mut used = PAGE + (RAW + METADATA) * usize::from(limit);
        for &(at, cost) in self.0.iter().rev() {
            used = used.saturating_add(cost);
            if used > ALLOWANCE {
                return Some(at.saturating_add(WINDOW));
            }
        }
        None
    }

    /// If the process exits during the page, its requests still count. The
    /// same mailbox lease replaces this estimate when the page returns.
    pub(super) fn reserve(&self, mailbox: &Mailbox, limit: u16, clock: i64) -> Result<()> {
        self.clone()
            .save(mailbox, clock, PAGE + (RAW + METADATA) * usize::from(limit))
    }

    pub(super) fn record(
        self,
        mailbox: &Mailbox,
        limit: u16,
        result: &spoke_sync::Result<Page>,
        clock: i64,
    ) -> Result<()> {
        let units = match result {
            Ok(page) => {
                let envelopes = page
                    .messages
                    .iter()
                    .filter(|m| spoke_sync::body_unavailable(m))
                    .count();
                // A body or its metadata fallback can have disappeared.
                RAW * (page.messages.len() + page.removed.len())
                    + METADATA
                        * (envelopes
                            + page.removed.len()
                            + page.gmail_revalidated.len()
                            + page.gmail_extra_metadata)
                    + (RAW + METADATA) * page.deferred.len()
            }
            // A page can fail on its final GET. Count the attempt even when
            // the caller cancelled or the cursor cannot be advanced.
            Err(_) => (RAW + METADATA) * usize::from(limit),
        };
        self.save(mailbox, clock, PAGE + units)
    }

    fn save(mut self, mailbox: &Mailbox, clock: i64, cost: usize) -> Result<()> {
        if let Some((at, total)) = self.0.last_mut()
            && *at == clock
        {
            *total += cost;
        } else {
            self.0.push((clock, cost));
        }
        mailbox.set(KEY, &self)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_exactly_the_budget_and_free_only_as_many_old_pages_as_needed() {
        // 12 bodies and 12 potential fallbacks, plus the listing.
        assert_eq!(Reads(vec![(1, 3832)]).resume_at(12), None);
        assert_eq!(Reads(vec![(1, 3833)]).resume_at(12), Some(61));
        let full = Reads(vec![
            (1, 728),
            (4, 728),
            (9, 728),
            (17, 728),
            (29, 728),
            (32, 728),
        ]);
        assert_eq!(full.resume_at(12), Some(61));
        assert_eq!(full.resume_at(16), Some(64));
    }
}
