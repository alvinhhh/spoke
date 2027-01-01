//! The only persistent value for this feature. The vault key does not depend on model choice.
use super::*;
use serde::Serialize;
use spoke_model::Provider;
use spoke_sync::inference;

const SETTING: &str = "inferenceEndpoint";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Route {
    pub endpoint: Endpoint,
    pub endpoint_id: String,
    // A saved address alone never enables sharing mail after an upgrade.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cloud_for: Option<Provider>,
}

impl Route {
    pub fn new(m: &Mailbox, endpoint: Endpoint) -> Result<Self> {
        let mut hash = Sha256::new();
        serde_json::to_writer(
            &mut hash,
            &(
                "spoke.endpoint.v1",
                &m.account.id,
                &m.generation,
                endpoint.provider,
                &endpoint.base_url,
            ),
        )?;
        Ok(Self {
            cloud_for: (!m.account.sample && !endpoint.local()).then_some(m.account.provider),
            endpoint,
            endpoint_id: format!("{:x}", hash.finalize()),
        })
    }

    pub fn verify(&self, endpoint_id: &str) -> Result<()> {
        if self.endpoint_id != endpoint_id {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    fn eligible(&self, m: &Mailbox) -> bool {
        if self.endpoint.local() || m.account.sample {
            self.cloud_for.is_none()
        } else {
            // A compatible URL can forward mail anywhere. For Gmail, only the
            // built-in services with fixed, validated API origins are available.
            self.cloud_for == Some(m.account.provider)
                && (m.account.provider != Provider::Gmail
                    || matches!(
                        self.endpoint.provider,
                        inference::Provider::Openai | inference::Provider::Anthropic
                    ))
        }
    }

    pub fn confirm(&self, m: &Mailbox, cloud: bool, billing: bool) -> Result<()> {
        // A loopback daemon can still forward a request or bill for it.
        if !self.eligible(m) || !cloud || !billing {
            return Err(Error::Denied);
        }
        Ok(())
    }

    pub fn selected(m: &Mailbox) -> Result<Self> {
        Self::load(m)?
            .filter(|r| r.eligible(m))
            .ok_or(Error::Denied)
    }

    fn load(m: &Mailbox) -> Result<Option<Self>> {
        let Some(raw) = m.get::<Value>(SETTING)? else {
            return Ok(None);
        };
        let Ok(saved) = serde_json::from_value::<Self>(raw) else {
            return Ok(None);
        };
        let Ok(endpoint) = saved.endpoint.validated() else {
            return Ok(None);
        };
        let mut route = Self::new(m, endpoint)?;
        route.cloud_for = saved.cloud_for;
        Ok((route.endpoint_id == saved.endpoint_id).then_some(route))
    }

    pub fn save(&self, m: &Mailbox) -> Result<()> {
        Ok(m.set(SETTING, self)?)
    }

    pub fn clear(m: &Mailbox) -> Result<()> {
        Ok(m.clear(SETTING)?)
    }

    pub fn status(m: &Mailbox, candidate: Option<&Self>) -> Result<Value> {
        let saved = Self::load(m)?;
        let shown = candidate.or(saved.as_ref());
        let eligible = shown.is_none_or(|r| r.eligible(m));
        Ok(json!({
            "eligible": eligible,
            "sampleOnly": m.account.sample || !eligible,
            "localOnly": false,
            "gmailDirectOnly": !m.account.sample && m.account.provider == Provider::Gmail,
            "enabled": eligible && saved.as_ref().is_some_and(|s| s.eligible(m) && Some(&s.endpoint) == shown.map(|r| &r.endpoint)),
            "endpoint": shown.map(|r| &r.endpoint),
            "endpointId": shown.map(|r| &r.endpoint_id),
            "loopback": shown.is_some_and(|r| r.endpoint.local()),
        }))
    }
}

impl From<inference::Error> for Error {
    fn from(error: inference::Error) -> Self {
        use inference::Error::*;
        match error {
            Invalid => Self::Invalid,
            Unauthorized => Self::Unauthorized,
            Denied => Self::Denied,
            RateLimited => Self::RateLimited,
            Offline => Self::Offline,
            Unavailable => Self::Unavailable,
            Cancelled => Self::Cancelled,
        }
    }
}

/// Both operations are blocking. Invoke only after releasing the engine and request locks.
pub(super) trait Backend {
    fn models(
        &self,
        endpoint: &Endpoint,
        key: Zeroizing<String>,
        cancel: &Cancel,
    ) -> Result<Vec<String>>;
    fn call(
        &self,
        endpoint: &Endpoint,
        key: Zeroizing<String>,
        system: &str,
        user: &str,
        cancel: &Cancel,
    ) -> Result<String>;
}

pub(super) struct Network;

impl Backend for Network {
    fn models(
        &self,
        endpoint: &Endpoint,
        key: Zeroizing<String>,
        cancel: &Cancel,
    ) -> Result<Vec<String>> {
        Ok(endpoint.models(key, cancel)?)
    }

    fn call(
        &self,
        endpoint: &Endpoint,
        key: Zeroizing<String>,
        system: &str,
        user: &str,
        cancel: &Cancel,
    ) -> Result<String> {
        Ok(endpoint.call(key, system, user, cancel)?)
    }
}
