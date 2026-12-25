use super::*;
use spoke_store::Mailbox;

const LIFETIME: i64 = 15 * 60;

/// A provider-confirmed change for one encrypted mailbox. The UI must show
/// both addresses, and return the same decision token it received.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AddressOffer {
    account_id: String,
    previous_address: String,
    new_address: String,
    pub(super) challenge: String,
    expires_at: i64,
}

fn bound(m: &Mailbox) -> Result<String> {
    if m.account.sample || m.account.provider.is_standard() {
        return Err(Error::WrongAccount);
    }
    let subject = m.get::<String>("subject")?.ok_or(Error::WrongAccount)?;
    if subject.is_empty() || identity(m.account.provider, &subject) != m.account.id {
        return Err(Error::WrongAccount);
    }
    Ok(subject)
}

pub(super) fn offer(m: &Mailbox, profile: &spoke_sync::Profile) -> Result<()> {
    if bound(m)? != profile.id {
        return Err(Error::WrongAccount);
    }
    m.set(
        "addressChange",
        &AddressOffer {
            account_id: m.account.id.clone(),
            previous_address: m.account.email.clone(),
            new_address: profile.email.clone(),
            challenge: spoke_store::random_id(),
            expires_at: now() + LIFETIME,
        },
    )?;
    Ok(())
}

pub(crate) fn address_offer(m: &Mailbox) -> Result<Option<AddressOffer>> {
    if m.account.sample || m.account.provider.is_standard() {
        return Ok(None);
    }
    let Some(offer) = m.get::<AddressOffer>("addressChange")? else {
        return Ok(None);
    };
    let remaining = offer.expires_at.saturating_sub(now());
    if !(1..=LIFETIME).contains(&remaining)
        || offer.account_id != m.account.id
        || offer.previous_address != m.account.email
    {
        return Ok(None);
    }
    Ok(Some(offer))
}

/// A newer sign-in can replace the pending offer during a successful sync.
pub(super) fn clear_matching(m: &Mailbox, challenge: &str) -> Result<()> {
    if address_offer(m)?.is_some_and(|current| current.challenge == challenge) {
        m.clear("addressChange")?;
    }
    Ok(())
}

impl Engine {
    pub(crate) fn confirm_address(
        &self,
        id: &str,
        old: &str,
        new: &str,
        challenge: &str,
        cancel: &Cancel,
    ) -> Result<Value> {
        let mut state = self.lock()?;
        check(cancel)?;
        let m = state.store.mailbox(id)?;
        bound(m)?;
        let offer = address_offer(m)?.ok_or(Error::Conflict)?;
        if offer.challenge != challenge || offer.previous_address != old || offer.new_address != new
        {
            return Err(Error::Conflict);
        }
        if self.busy.lock().map_err(|_| Error::Internal)?.contains(id) {
            return Err(Error::SyncBusy);
        }
        let result = state.store.change_primary(id, old, new);
        // The mailbox can commit before a catalog write fails. Refresh open
        // views even when completing the catalog update needs a restart.
        state.changed(vec![]);
        value(&result?)
    }
}
