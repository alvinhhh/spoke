//! One consistent read for the Drafts and Outbox controls. No message bodies
//! cross the native boundary unless the caller asks for short draft excerpts.
use super::*;
use spoke_store::{DraftRow, DraftTrouble, EarlierSend, Outbox, UncertainSend};

#[derive(Serialize)]
pub(super) struct DraftPage {
    rows: Vec<DraftRow>,
    more: bool,
}

#[derive(Serialize)]
pub(super) struct DeliveryIssues {
    drafts: Vec<DraftTrouble>,
    uncertain: Vec<UncertainSend>,
    earlier: Vec<EarlierSend>,
}

impl DeliveryIssues {
    pub(super) fn read(m: &Mailbox, cancel: &Cancel) -> Result<Self> {
        check(cancel)?;
        let drafts = m.draft_troubles()?;
        check(cancel)?;
        let uncertain = m.uncertain_sends()?;
        check(cancel)?;
        let earlier = m.earlier_sends_until(|| cancel.load(Ordering::Acquire))?;
        check(cancel)?;
        Ok(Self {
            drafts,
            uncertain,
            earlier,
        })
    }
}

#[derive(Serialize)]
pub(super) struct Overview {
    drafts: DraftPage,
    delivery: BTreeMap<String, DeliveryIssues>,
    outbox: Vec<Outbox>,
    searches: BTreeMap<String, String>,
    #[serde(rename = "savedSearches", skip_serializing_if = "Option::is_none")]
    saved_searches: Option<Vec<saved_searches::SavedSearch>>,
}

impl Overview {
    pub(super) fn include_saved_searches(
        &mut self,
        state: &State,
        account: Option<&str>,
        cancel: &Cancel,
    ) -> Result<()> {
        self.saved_searches = Some(match account {
            Some(id) => saved_searches::rows(vec![(id, self.searches.clone())]),
            None => state.saved_searches(None, cancel)?,
        });
        Ok(())
    }
}

impl DraftPage {
    fn finish(
        state: &State,
        mut rows: Vec<DraftRow>,
        limit: usize,
        include_preview: bool,
        thread: Option<&str>,
        cancel: &Cancel,
    ) -> Result<Self> {
        let more = rows.len() > limit;
        rows.truncate(limit);
        if include_preview {
            for row in &mut rows {
                check(cancel)?;
                state
                    .store
                    .mailbox(&row.account_id)?
                    .add_draft_preview(row, thread)?;
            }
        }
        check(cancel)?;
        Ok(Self { rows, more })
    }

    fn bounds(limit: Option<usize>, offset: Option<usize>) -> Result<(usize, usize)> {
        let limit = limit.unwrap_or(100);
        let offset = offset.unwrap_or(0);
        if !(1..=200).contains(&limit) || offset > 10_000 {
            return Err(Error::Invalid);
        }
        Ok((limit, offset))
    }
}

impl State {
    pub(super) fn thread_draft_page(
        &self,
        account: &str,
        thread: &str,
        include_preview: bool,
        limit: Option<usize>,
        offset: Option<usize>,
        cancel: &Cancel,
    ) -> Result<DraftPage> {
        let (limit, offset) = DraftPage::bounds(limit, offset)?;
        check(cancel)?;
        let rows = self
            .store
            .mailbox(account)?
            .thread_draft_rows(thread, limit + 1, offset)?;
        DraftPage::finish(self, rows, limit, include_preview, Some(thread), cancel)
    }

    pub(super) fn draft_page(
        &self,
        account: Option<&str>,
        include_preview: bool,
        limit: Option<usize>,
        offset: Option<usize>,
        cancel: &Cancel,
    ) -> Result<DraftPage> {
        let (limit, offset) = DraftPage::bounds(limit, offset)?;
        let mut rows = vec![];
        for m in self.boxes(account)? {
            check(cancel)?;
            rows.extend(m.draft_rows(offset + limit + 1)?);
        }
        rows.sort_unstable_by(|a, b| {
            b.updated
                .cmp(&a.updated)
                .then_with(|| a.account_id.cmp(&b.account_id))
                .then_with(|| a.id.cmp(&b.id))
        });
        rows.drain(..offset.min(rows.len()));
        DraftPage::finish(self, rows, limit, include_preview, None, cancel)
    }

    pub(super) fn overview(
        &self,
        account: Option<&str>,
        draft_account: Option<&str>,
        include_preview: bool,
        limit: Option<usize>,
        offset: Option<usize>,
        cancel: &Cancel,
    ) -> Result<Overview> {
        if draft_account.is_some() && account.is_some() && draft_account != account {
            return Err(Error::WrongAccount);
        }
        let drafts = self.draft_page(
            draft_account.or(account),
            include_preview,
            limit,
            offset,
            cancel,
        )?;
        let mut delivery = BTreeMap::new();
        let mut outbox = vec![];
        for m in self.boxes(account)? {
            delivery.insert(m.account.id.clone(), DeliveryIssues::read(m, cancel)?);
            outbox.extend(m.outbox()?);
            check(cancel)?;
        }
        let searches = match account {
            Some(id) => self.store.mailbox(id)?.get("searches")?.unwrap_or_default(),
            None => BTreeMap::new(),
        };
        check(cancel)?;
        Ok(Overview {
            drafts,
            delivery,
            outbox,
            searches,
            saved_searches: None,
        })
    }
}
