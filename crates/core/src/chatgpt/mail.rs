//! The composer owns the one-use approval. No mailbox text is accepted by the sign-in API.
use super::{Call, Engine, Failure, Opened, Problem, Saved, admit, ledger};
use crate::{Cancel, Error, Result, check};
use serde::Serialize;
use serde_json::{Value, json};
use spoke_model::Provider;
use spoke_plan::{CancelToken, ConnectionId, ErrorKind, MailPreview};
use spoke_store::Mailbox;

pub(crate) fn supported(m: &Mailbox) -> bool {
    !m.account.sample
        && matches!(
            m.account.provider,
            Provider::Gmail | Provider::Graph | Provider::Imap | Provider::Pop3
        )
}

/// Bound into the draft fingerprint. Never expose the opaque credential identifier to a client.
#[derive(Serialize, PartialEq)]
pub(crate) struct Route {
    provider: Provider,
    generation: String,
    connection: ConnectionId,
    model: String,
}

impl Route {
    pub(crate) fn load(m: &Mailbox, model: &str) -> Result<Self> {
        if !supported(m) {
            return Err(Error::Denied);
        }
        let saved = m
            .get::<Saved>(ledger::SETTING)?
            .ok_or(Error::Unauthorized)?;
        if saved.ending.is_some() || saved.controls.paused {
            return Err(Error::Denied);
        }
        Ok(Self {
            provider: m.account.provider,
            generation: m.generation.clone(),
            connection: saved.connection.ok_or(Error::Unauthorized)?,
            model: model.to_owned(),
        })
    }

    pub(crate) fn verify(&self, m: &Mailbox) -> Result<()> {
        if *self != Self::load(m, &self.model)? {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    // Called without the store lock. Opening a session may need the platform credential store.
    fn open<'a>(
        &self,
        engine: &'a Engine,
        account: &str,
        cancel: &'a Cancel,
    ) -> Result<(Call<'a>, Opened)> {
        check(cancel)?;
        let (call, eligible) = engine.chatgpt.call(engine, account.to_owned(), cancel)?;
        if !eligible
            || call.owner.generation != self.generation
            || call.account.kind() != spoke_plan::AccountKind::Real
        {
            return Err(Error::WrongAccount);
        }
        let opened = call
            .open(false)
            .map_err(host_error)?
            .ok_or(Error::Unauthorized)?;
        if opened.1.info().id != self.connection {
            return Err(Error::Conflict);
        }
        admit(&opened.1.usage()).map_err(plan_error)?;
        check(cancel)?;
        Ok((call, opened))
    }

    pub(crate) fn prepare(
        &self,
        engine: &Engine,
        account: &str,
        cancel: &Cancel,
        instructions: &'static str,
        input: &str,
    ) -> Result<(MailPreview, Value)> {
        let (_, (plan, session)) = self.open(engine, account, cancel)?;
        let preview = plan
            .run(|| session.preview_mail(&self.model, instructions, input))
            .map_err(plan_error)?;
        let info = session.info();
        Ok((preview, json!({"label": info.label, "tag": info.tag})))
    }

    pub(crate) fn submit(
        &self,
        engine: &Engine,
        account: &str,
        cancel: &Cancel,
        approved: MailPreview,
    ) -> Result<String> {
        let (call, (plan, session)) = self.open(engine, account, cancel)?;
        let _slot = call.slot().map_err(plan_error)?;
        if !approved.is_current(&session) {
            return Err(Error::Conflict);
        }
        let stop = CancelToken::new();
        check(cancel)?;
        call.ask(&plan, &stop, || session.draft_mail(approved, &stop))
            .map_err(plan_error)
    }
}

fn host_error(problem: Problem) -> Error {
    match problem {
        Problem::Host(error) => error,
        Problem::Chat(failure) => plan_error(failure),
    }
}

// Use the same recoveries as the other writing tools. Never pass provider text or tokens through.
fn plan_error(failure: Failure) -> Error {
    use ErrorKind::*;
    match failure.kind() {
        Some(UnknownConnection | SignInRequired | CredentialRejected | PlanAccessNotGranted) => {
            Error::Unauthorized
        }
        Some(Cancelled) => Error::Cancelled,
        Some(ApprovalInvalid | ModelNotVerified | UnknownModel) => Error::Conflict,
        Some(UsageLimitReached | LocalCapReached | RateLimited) => Error::RateLimited,
        Some(Network | Timeout) => Error::Offline,
        Some(NotEligible | Restricted | UsagePaused | Refused | BindingMismatch) => Error::Denied,
        Some(InvalidInput) => Error::Invalid,
        _ => Error::Unavailable,
    }
}
