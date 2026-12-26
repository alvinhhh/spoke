//! A server cursor advances by a whole page. A reader on a slow connection
//! can see the verified prefix while the remaining IDs wait in the encrypted
//! mailbox alongside that cursor. Only the provider supplies continuation URLs.
use super::*;
use coverage::Budget;
use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

const MAX_IDS: usize = 100;

pub(super) struct Window {
    until: Instant,
    deferred: OnceLock<Vec<String>>,
}

impl Window {
    pub(super) fn new() -> Self {
        Self {
            until: Instant::now() + Duration::from_secs(5),
            deferred: OnceLock::new(),
        }
    }

    fn save(&self, ids: &[&str]) -> Result<()> {
        self.deferred
            .set(ids.iter().map(|id| (*id).to_owned()).collect())
            .map_err(|_| Error::Invalid)
    }
}

impl<T: Transport> Client<T> {
    /// IDs from an interactive page that still need a verified envelope.
    /// The provider may have returned these even on its very last page.
    pub fn deferred_search_ids(&self) -> &[String] {
        self.window
            .as_ref()
            .and_then(|w| w.deferred.get())
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// Re-read current message state on resume. A move or deletion may have
    /// happened since the provider returned the original list.
    pub fn resume_search(&self, ids: &[String]) -> Result<(Page, Coverage)> {
        if self.window.is_none() || ids.is_empty() || ids.len() > MAX_IDS {
            return Err(Error::Invalid);
        }
        let mut page = Page::default();
        let ids: Vec<_> = ids.iter().map(String::as_str).collect();
        self.load_ids(&mut page, &ids, |id| match self.account.provider {
            Provider::Graph => self.message_by_id(id, true),
            Provider::Gmail => self.gmail_message(id),
            _ => Err(Error::Unsupported),
        })?;
        let coverage = Coverage::of(&page);
        Ok((page, coverage))
    }

    pub(super) fn load_ids(
        &self,
        page: &mut Page,
        ids: &[&str],
        mut load: impl FnMut(&str) -> Result<Message>,
    ) -> Result<()> {
        self.load_page_ids(page, ids, |id, allow_request| {
            if allow_request {
                load(id)
            } else {
                Err(Error::WindowClosed)
            }
        })
    }

    /// On expiry a provider can still return data already in the listing.
    /// It must leave any remaining network work to a fresh client.
    pub(super) fn load_page_ids(
        &self,
        page: &mut Page,
        ids: &[&str],
        mut load: impl FnMut(&str, bool) -> Result<Message>,
    ) -> Result<()> {
        let mut budget = Budget::default();
        let mut deferred = Vec::new();
        if self.window.is_some()
            && (ids.len() > MAX_IDS
                || ids
                    .iter()
                    .any(|id| id.is_empty() || id.len() > 4096 || id.contains(char::is_control)))
        {
            return Err(Error::Protocol);
        }
        for (index, &id) in ids.iter().enumerate() {
            // Always try the first item. Otherwise a slow initial request
            // could leave the same page stuck forever.
            let window = self.window.as_ref().filter(|_| index != 0);
            let allow_request =
                deferred.is_empty() && window.is_none_or(|w| Instant::now() < w.until);
            let loaded = load(id, allow_request);
            if let Some(w) = window
                && (matches!(loaded, Err(Error::WindowClosed))
                    || (matches!(loaded, Err(Error::Offline)) && Instant::now() >= w.until))
            {
                deferred.push(id);
                continue;
            }
            // Authorization failures and provider throttles must still
            // reach the caller, even after we have verified other items.
            budget.add(page, id, loaded)?;
        }
        if let Some(window) = &self.window
            && !deferred.is_empty()
        {
            window.save(&deferred)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Error, Request, Response};

    struct Never;
    impl Transport for Never {
        fn execute(&self, _: Request) -> Result<Response> {
            panic!("the synthetic loader does all the work")
        }
    }

    fn limited() -> Client<Never> {
        Client {
            account: Account {
                id: "work".into(),
                provider: Provider::Graph,
                email: "owner@example.org".into(),
                name: String::new(),
                aliases: vec![],
                signature: String::new(),
                sample: false,
            },
            transport: Never,
            folder_ids: Default::default(),
            skip_failing: true,
            window: Some(Window {
                until: Instant::now(),
                deferred: OnceLock::new(),
            }),
        }
    }

    #[test]
    fn a_slow_graph_listing_uses_known_envelopes_and_defers_only_network_work() {
        struct Listed;
        impl Transport for Listed {
            fn execute(&self, req: Request) -> Result<Response> {
                let body = match req.url().path() {
                    "/v1.0/me/messages" => {
                        let items: Vec<_> = (0..20).map(|n| serde_json::json!({
                            "id": format!("m{n}"), "conversationId": "t", "isRead": true,
                            "parentFolderId": if n == 2 { "unknown" } else { "In" },
                            "flag": {}, "categories": [], "changeKey": "42", "bccRecipients": [],
                            "subject": format!("Result {n}")
                        })).collect();
                        serde_json::json!({"value":items}).to_string()
                    }
                    "/v1.0/me/mailFolders/inbox" => r#"{"id":"In"}"#.into(),
                    "/v1.0/me/messages/m0/$value" => "Subject: Result 0\r\n\r\nFirst".into(),
                    _ => panic!("no further requests allowed after the first item"),
                };
                Ok(Response {
                    status: 200,
                    retry_after: None,
                    body: body.into_bytes(),
                })
            }
        }
        let pass = Client {
            account: limited().account,
            transport: Listed,
            folder_ids: Default::default(),
            skip_failing: true,
            window: limited().window,
        };
        let page = pass.search("result", None, 20).unwrap();
        assert_eq!(page.messages.len(), 19);
        assert_eq!(page.messages[0].body, "First");
        for m in &page.messages[1..] {
            assert_eq!(m.folder, "inbox");
            assert_eq!(m.subject, format!("Result {}", &m.id[1..]));
            assert!(crate::body_unavailable(m));
        }
        assert_eq!(pass.deferred_search_ids(), ["m2"]);
    }

    #[test]
    fn a_slow_first_lookup_still_makes_progress_and_defers_the_tail_in_order() {
        let mut ids = vec!["a".to_string(), "b".into(), "c".into()];
        let mut seen = vec![];
        while !ids.is_empty() {
            let pass = limited();
            let mut page = Page::default();
            let list = ids.iter().map(String::as_str).collect::<Vec<_>>();
            pass.load_ids(&mut page, &list, |id| {
                seen.push(id.to_string());
                if id == "b" {
                    return Err(Error::NotFound);
                }
                Ok(Message {
                    id: id.into(),
                    ..Default::default()
                })
            })
            .unwrap();
            assert_eq!(page.messages.len() + page.removed.len(), 1);
            assert_eq!(pass.deferred_search_ids(), &ids[1..]);
            ids = pass.deferred_search_ids().to_vec();
        }
        assert_eq!(seen, ["a", "b", "c"]);
    }

    #[test]
    fn only_timeouts_after_progress_may_split_a_page() {
        for (failure, split) in [
            (Error::WindowClosed, true),
            (Error::Unauthorized, false),
            (Error::RateLimited { retry_after: 30 }, false),
            (Error::Protocol, false),
        ] {
            let mut pass = limited();
            pass.window = Some(Window::new());
            let mut page = Page::default();
            let loaded = pass.load_ids(&mut page, &["a", "b", "c"], |id| {
                if id == "a" {
                    Ok(Message::default())
                } else {
                    Err(failure)
                }
            });
            if split {
                assert_eq!(loaded, Ok(()));
                assert_eq!(pass.deferred_search_ids(), ["b", "c"]);
            } else {
                assert_eq!(loaded, Err(failure));
                assert!(pass.deferred_search_ids().is_empty());
            }
        }
        assert_eq!(
            limited().load_ids(&mut Page::default(), &["a"], |_| Err(Error::WindowClosed)),
            Err(Error::WindowClosed)
        );
    }

    #[test]
    fn deferred_ids_are_only_accepted_on_a_bounded_interactive_page() {
        let mut pass = limited();
        assert_eq!(pass.resume_search(&[]), Err(Error::Invalid));
        assert_eq!(
            pass.resume_search(&vec!["a".to_string(); MAX_IDS + 1]),
            Err(Error::Invalid)
        );
        assert_eq!(pass.resume_search(&["a\n".into()]), Err(Error::Protocol));
        pass.window = None;
        assert_eq!(pass.resume_search(&["a".into()]), Err(Error::Invalid));
    }
}
