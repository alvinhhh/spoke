use super::array;
use crate::{Client, Error, Method, Result, Transport, mime, required};
use serde_json::Value;
use spoke_model::Provider;
use std::collections::HashMap;

const MAX_SEND_AS_ROWS: usize = 256;
const MAX_SEND_AS_BYTES: usize = 256 * 1024;

impl<T: Transport> Client<T> {
    /// Call after local checks and directly before the provider write. Never
    /// substitute the primary if the grant changed since the editor opened.
    pub(crate) fn check_sender(&self, sender: &str) -> Result<()> {
        if sender.eq_ignore_ascii_case(&self.account.email) {
            return Ok(());
        }
        if self.account.provider != Provider::Gmail {
            return Err(Error::AccountMismatch);
        }
        // A malformed settings response precedes any write. Never turn it
        // into a missing draft or an ambiguous send.
        let aliases = self.verified_gmail_aliases().map_err(|error| match error {
            Error::RateLimited { .. }
            | Error::Offline
            | Error::Server
            | Error::WindowClosed
            | Error::Unauthorized
            | Error::Forbidden => error,
            _ => Error::SenderCheckFailed,
        })?;
        if aliases.iter().any(|a| a.eq_ignore_ascii_case(sender)) {
            Ok(())
        } else {
            Err(Error::SenderUnavailable)
        }
    }

    /// Verified alternate senders in Gmail's order. The primary address comes
    /// from the connected account, regardless of the default sender in Gmail.
    pub fn verified_gmail_aliases(&self) -> Result<Vec<String>> {
        if self.account.provider != Provider::Gmail {
            return Err(Error::Unsupported);
        }
        let request = self
            .request(Method::GET, &["settings", "sendAs"])?
            .query("fields", "sendAs(sendAsEmail,isPrimary,verificationStatus)");
        let body = self.bytes(request)?;
        if body.len() > MAX_SEND_AS_BYTES {
            return Err(Error::TooLarge);
        }
        let settings = serde_json::from_slice(&body).map_err(|_| Error::Protocol)?;
        aliases(&settings, &self.account.email)
    }
}

fn aliases(settings: &Value, account: &str) -> Result<Vec<String>> {
    let rows = array(settings, "sendAs")?;
    if rows.len() > MAX_SEND_AS_ROWS {
        return Err(Error::TooLarge);
    }
    let mut primary = false;
    let mut seen = HashMap::new();
    let mut aliases = Vec::new();
    for row in rows {
        let email = required(row, "sendAsEmail")?;
        if email.len() > 254 || !email.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::Protocol);
        }
        mime::address(email).map_err(|_| Error::Protocol)?;
        // Gmail can omit false booleans and the primary's verification status.
        let is_primary = match row.get("isPrimary") {
            None => false,
            Some(Value::Bool(flag)) => *flag,
            _ => return Err(Error::Protocol),
        };
        let status = row
            .get("verificationStatus")
            .map(|_| required(row, "verificationStatus"))
            .transpose()?;
        if is_primary != email.eq_ignore_ascii_case(account) {
            return Err(Error::AccountMismatch);
        }
        if is_primary {
            if primary || !matches!(status, None | Some("accepted")) {
                return Err(Error::Protocol);
            }
            primary = true;
            continue;
        }
        match seen.insert(email.to_ascii_lowercase(), status) {
            Some(previous) if previous != status => return Err(Error::Protocol),
            None if status == Some("accepted") => aliases.push(email.to_owned()),
            _ => {}
        }
    }
    if !primary {
        return Err(Error::Protocol);
    }
    Ok(aliases)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Request, Response};
    use serde_json::json;
    use spoke_model::Account;
    use std::sync::Mutex;

    const ME: &str = "me@example.test";

    struct Mock(Mutex<Option<Response>>);

    impl Transport for Mock {
        fn execute(&self, req: Request) -> Result<Response> {
            assert_eq!(req.method(), Method::GET);
            assert!(req.body().is_empty());
            let url = req.url();
            let data = match url.path() {
                "/gmail/v1/users/me/profile" => json!({"emailAddress": ME}),
                "/v1/userinfo" => json!({"sub":"subject"}),
                "/v1.0/me" => json!({"mail": ME, "id":"subject"}),
                "/gmail/v1/users/me/settings/sendAs" => {
                    assert_eq!(url.scheme(), "https");
                    assert_eq!(url.host_str(), Some("gmail.googleapis.com"));
                    let mut pairs = url.query_pairs();
                    let (key, value) = pairs.next().unwrap();
                    assert_eq!(key, "fields");
                    assert_eq!(value, "sendAs(sendAsEmail,isPrimary,verificationStatus)");
                    assert!(pairs.next().is_none());
                    return Ok(self.0.lock().unwrap().take().expect("unexpected request"));
                }
                _ => panic!("unexpected endpoint"),
            };
            Ok(Response {
                status: 200,
                retry_after: None,
                body: data.to_string().into_bytes(),
            })
        }
    }

    fn client(provider: Provider, response: Option<Response>) -> Client<Mock> {
        let account = Account {
            id: "work".into(),
            provider,
            email: ME.into(),
            name: "Test User".into(),
            aliases: vec!["stale@example.test".into()],
            signature: String::new(),
            sample: false,
        };
        Client::with_transport_bound(account, Mock(Mutex::new(response)), "subject").unwrap()
    }

    fn discover(status: u16, body: Vec<u8>) -> Result<Vec<String>> {
        client(
            Provider::Gmail,
            Some(Response {
                status,
                retry_after: None,
                body,
            }),
        )
        .verified_gmail_aliases()
    }

    fn primary() -> Value {
        json!({"sendAsEmail":"ME@example.test", "isPrimary":true})
    }

    #[test]
    fn only_verified_alternates_are_returned_once() {
        let settings = json!({"sendAs":[
            {"sendAsEmail":"Team+Help@example.test","verificationStatus":"accepted"},
            {"sendAsEmail":"pending@example.test","verificationStatus":"pending","isDefault":true},
            primary(),
            {"sendAsEmail":"team+help@EXAMPLE.test","verificationStatus":"accepted","isPrimary":false},
            {"sendAsEmail":"unknown@example.test"},
            {"sendAsEmail":"other@example.test","verificationStatus":"ACCEPTED"},
            {"sendAsEmail":"a@example.test","verificationStatus":"accepted","isPrimary":false}
        ]});
        assert_eq!(
            discover(200, settings.to_string().into_bytes()).unwrap(),
            ["Team+Help@example.test", "a@example.test"]
        );
        assert!(
            aliases(&json!({"sendAs":[primary()]}), ME)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn conflicting_or_missing_identities_reject_the_entire_list() {
        let accepted = json!({"sendAsEmail":"alias@example.test","verificationStatus":"accepted"});
        for rows in [
            json!([accepted]),
            json!([accepted, primary(), primary()]),
            json!([accepted, {"sendAsEmail":"other@example.test","isPrimary":true}]),
            json!([primary(), {"sendAsEmail": ME, "verificationStatus":"accepted"}]),
            json!([{"sendAsEmail": ME, "isPrimary":true, "verificationStatus":"pending"}]),
            json!([primary(), accepted, {"sendAsEmail":"Alias@example.test","verificationStatus":"pending"}]),
            json!([primary(), {"sendAsEmail":"ALIAS@example.test"}, accepted]),
        ] {
            assert!(aliases(&json!({"sendAs":rows}), ME).is_err());
        }
    }

    #[test]
    fn malformed_rows_do_not_grant_sender_access() {
        for address in [
            "Team <a@example.test>",
            "a@example.test,b@example.test",
            "a@example.test\r\nBcc:other@example.test",
            "a\t@example.test",
            "a\0@example.test",
            "invalid",
            " me@example.test",
        ] {
            let row = json!({"sendAsEmail":address, "verificationStatus":"accepted"});
            assert_eq!(
                aliases(&json!({"sendAs":[primary(), row]}), ME),
                Err(Error::Protocol)
            );
        }
        for row in [
            json!({"sendAsEmail":"a@example.test","isPrimary":"false","verificationStatus":"accepted"}),
            json!({"sendAsEmail":"a@example.test","verificationStatus":true}),
            json!({"verificationStatus":"accepted"}),
        ] {
            assert_eq!(
                aliases(&json!({"sendAs":[primary(), row]}), ME),
                Err(Error::Protocol)
            );
        }
    }

    #[test]
    fn refusals_and_invalid_or_oversized_results_are_distinct_from_no_aliases() {
        assert_eq!(
            client(Provider::Graph, None).verified_gmail_aliases(),
            Err(Error::Unsupported)
        );
        assert_eq!(discover(403, vec![]), Err(Error::Forbidden));
        assert_eq!(discover(200, vec![]), Err(Error::Protocol));
        assert_eq!(discover(200, b"{}".to_vec()), Err(Error::Protocol));
        assert_eq!(
            discover(200, vec![b' '; MAX_SEND_AS_BYTES + 1]),
            Err(Error::TooLarge)
        );
        let rows = vec![primary(); MAX_SEND_AS_ROWS + 1];
        assert_eq!(aliases(&json!({"sendAs":rows}), ME), Err(Error::TooLarge));
    }
}
