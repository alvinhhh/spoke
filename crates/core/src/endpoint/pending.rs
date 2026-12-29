//! Each draft has at most one approval, running call or proposal. All are process-local.
use super::*;
use std::{
    sync::{Mutex, MutexGuard, PoisonError, atomic::Ordering},
    time::{Duration, Instant},
};

const MAX_OPEN: usize = 8;
const APPROVAL: Duration = Duration::from_secs(180);
// Submission must begin within the preview window. A call that was approved
// in time has its own 90-second transport limit plus local processing time.
const CALL: Duration = Duration::from_secs(120);
const REVIEW: Duration = Duration::from_secs(900);

#[derive(Default)]
pub(super) struct Pending(Mutex<Vec<Ticket>>);

pub(super) struct Ticket {
    pub id: String,
    request: String,
    account: String,
    draft: String,
    snapshot: [u8; 32],
    pub expires: i64,
    until: Instant,
    pub stage: Stage,
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub plan: Option<Box<PlanRequest>>,
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub(super) struct PlanRequest {
    pub route: std::sync::Arc<crate::chatgpt::mail::Route>,
    pub preview: Option<spoke_plan::MailPreview>,
}

pub(super) enum Stage {
    Preview(Order, [u8; 32]),
    Calling(Cancel),
    Review(String),
}

impl Ticket {
    pub fn preview(draft: &Draft, snapshot: [u8; 32], order: Order, prompt: &str) -> Self {
        let id = spoke_store::random_id();
        Self {
            request: id.clone(),
            id,
            account: draft.account_id.clone(),
            draft: draft.id.clone(),
            snapshot,
            expires: now() + APPROVAL.as_secs() as i64,
            until: Instant::now() + APPROVAL,
            stage: Stage::Preview(order, content(prompt)),
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            plan: None,
        }
    }

    pub fn current<'a>(&self, mailbox: &'a Mailbox, draft: &'a Draft) -> Result<Live<'a>> {
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        if let Some(plan) = &self.plan {
            plan.route.verify(mailbox)?;
            let (live, snapshot) = current(mailbox, draft, plan.route.as_ref())?;
            self.verify(snapshot)?;
            return Ok(live);
        }
        let (live, snapshot) = current(mailbox, draft, &Route::selected(mailbox)?)?;
        self.verify(snapshot)?;
        Ok(live)
    }

    pub fn start(&mut self, cancel: &Cancel) -> Result<(Order, [u8; 32])> {
        if self.expired() {
            return Err(Error::Unavailable);
        }
        let Stage::Preview(order, digest) =
            std::mem::replace(&mut self.stage, Stage::Calling(cancel.clone()))
        else {
            return Err(Error::Unavailable);
        };
        self.expires = now() + CALL.as_secs() as i64;
        self.until = Instant::now() + CALL;
        Ok((order, digest))
    }

    pub fn review(&mut self, message: String) {
        self.stage = Stage::Review(message);
        self.id = spoke_store::random_id();
        self.expires = now() + REVIEW.as_secs() as i64;
        self.until = Instant::now() + REVIEW;
    }

    pub fn verify(&self, snapshot: [u8; 32]) -> Result<()> {
        if self.snapshot != snapshot {
            return Err(Error::Conflict);
        }
        if self.expired() {
            return Err(Error::Unavailable);
        }
        Ok(())
    }

    fn expired(&self) -> bool {
        now() >= self.expires || Instant::now() >= self.until
    }

    fn stop(&self) {
        if let Stage::Calling(flag) = &self.stage {
            flag.store(true, Ordering::Release);
        }
    }
}

impl Pending {
    fn open(&self) -> MutexGuard<'_, Vec<Ticket>> {
        let mut open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        open.retain(|ticket| {
            if ticket.expired() {
                ticket.stop();
                return false;
            }
            true
        });
        open
    }

    pub fn cancel(&self, account: &str, id: Option<&str>) {
        self.open().retain(|t| {
            let end = t.account == account && id.is_none_or(|id| id == t.request || id == t.id);
            if end {
                t.stop();
            }
            !end
        });
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub fn cancel_plan(&self, account: &str) {
        self.open().retain(|ticket| {
            if ticket.account == account && ticket.plan.is_some() {
                ticket.stop();
                return false;
            }
            true
        });
    }

    pub fn add(&self, ticket: Ticket) {
        let mut open = self.open();
        if let Some(at) = open
            .iter()
            .position(|t| t.account == ticket.account && t.draft == ticket.draft)
        {
            open.remove(at).stop();
        } else if open.len() >= MAX_OPEN {
            open.remove(0).stop();
        }
        open.push(ticket);
    }

    pub fn take(
        &self,
        account: &str,
        id: &str,
        matches: impl Fn(&Stage) -> bool,
    ) -> Result<Ticket> {
        let mut open = self.open();
        let at = open
            .iter()
            .position(|t| t.account == account && t.id == id && matches(&t.stage))
            .ok_or(Error::Unavailable)?;
        Ok(open.remove(at))
    }
}

#[cfg(test)]
impl Pending {
    pub fn expire(&self) {
        for ticket in self.open().iter_mut() {
            ticket.until = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timely_approval_gets_a_separate_inference_deadline() {
        let make = || {
            Ticket::preview(
                &Draft::default(),
                [7; 32],
                Order::new(crate::device_model::prompt::Task::Write, "Reply"),
                "Hello",
            )
        };
        let mut ticket = make();
        ticket.until = Instant::now() + Duration::from_secs(2);
        ticket.expires = now() + 2;
        ticket.start(&Cancel::default()).unwrap();
        assert!(ticket.until > Instant::now() + Duration::from_secs(90));
        assert!(ticket.expires > now() + 90);
        let mut expired = make();
        expired.until = Instant::now();
        assert!(matches!(
            expired.start(&Cancel::default()),
            Err(Error::Unavailable)
        ));
    }
}
