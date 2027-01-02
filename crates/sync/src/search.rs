//! A server cursor advances by a whole page. A reader on a slow connection
//! can see verified messages while the remaining IDs wait in the encrypted
//! mailbox alongside that cursor. Only the provider supplies continuation URLs.
use super::*;
use coverage::Budget;
use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

/// Maximum number of message IDs in one interactive search continuation.
pub const MAX_SEARCH_IDS: usize = 100;

pub(super) struct Window {
    until: Instant,
    pending: OnceLock<Pending>,
}

#[derive(Default)]
struct Pending {
    deferred: Vec<String>,
    retry: Vec<String>,
}

impl Window {
    pub(super) fn new() -> Self {
        Self {
            until: Instant::now() + Duration::from_secs(5),
            pending: OnceLock::new(),
        }
    }
}

impl<T: Transport> Client<T> {
    /// IDs left when the interactive window closed. Resume these first.
    /// The provider may have returned these even on its very last page.
    pub fn deferred_search_ids(&self) -> &[String] {
        self.window
            .as_ref()
            .and_then(|w| w.pending.get())
            .map(|p| p.deferred.as_slice())
            .unwrap_or_default()
    }

    /// IDs whose individual lookup failed with a server error. Checkpoint
    /// these separately for a bounded retry after the other pages. A failed
    /// retry still means results are incomplete.
    pub fn retry_search_ids(&self) -> &[String] {
        self.window
            .as_ref()
            .and_then(|w| w.pending.get())
            .map(|p| p.retry.as_slice())
            .unwrap_or_default()
    }

    /// Re-read current message state on resume. A move or deletion may have
    /// happened since the provider returned the original list.
    pub fn resume_search(&self, ids: &[String]) -> Result<(Page, Coverage)> {
        if self.window.is_none() || ids.is_empty() || ids.len() > MAX_SEARCH_IDS {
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
                load(id).map(Some)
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
        mut load: impl FnMut(&str, bool) -> Result<Option<Message>>,
    ) -> Result<()> {
        let mut budget = Budget::default();
        let mut pending = Pending::default();
        if self.window.is_some()
            && (ids.len() > MAX_SEARCH_IDS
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
                pending.deferred.is_empty() && window.is_none_or(|w| Instant::now() < w.until);
            let Some(loaded) = load(id, allow_request).transpose() else {
                // An unchanged Inbox item has already been verified.
                continue;
            };
            // Even the first lookup can fail repeatedly. Keep the remaining
            // window available to siblings and leave normal sync untouched.
            if self.window.is_some() && matches!(loaded, Err(Error::Server)) {
                pending.retry.push(id.to_owned());
                continue;
            }
            if let Some(w) = window
                && (matches!(loaded, Err(Error::WindowClosed))
                    || (matches!(loaded, Err(Error::Offline)) && Instant::now() >= w.until))
            {
                pending.deferred.push(id.to_owned());
                continue;
            }
            // Authorization failures and provider throttles must still
            // reach the caller, even after we have verified other items.
            budget.add(page, id, loaded)?;
        }
        if let Some(window) = &self.window
            && (!pending.deferred.is_empty() || !pending.retry.is_empty())
        {
            window.pending.set(pending).map_err(|_| Error::Invalid)?;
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
            gmail_total: None,
            folder_ids: Default::default(),
            retry: crate::ContentRetry::Headers,
            window: Some(Window {
                until: Instant::now(),
                pending: OnceLock::new(),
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
            gmail_total: None,
            folder_ids: Default::default(),
            retry: crate::ContentRetry::Headers,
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
    fn a_metadata_failure_keeps_verified_siblings_and_only_retries_the_failed_id() {
        let mut pass = limited();
        pass.window = Some(Window::new());
        let mut page = Page::default();
        pass.load_ids(
            &mut page,
            &["before", "bad", "gone", "after"],
            |id| match id {
                "bad" => Err(Error::Server),
                "gone" => Err(Error::NotFound),
                _ => Ok(Message {
                    id: id.into(),
                    ..Default::default()
                }),
            },
        )
        .unwrap();
        let ids: Vec<_> = page.messages.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["before", "after"]);
        assert_eq!(page.removed, ["gone"]);
        assert_eq!(pass.retry_search_ids(), ["bad"]);
        assert!(pass.deferred_search_ids().is_empty());

        pass.window = None;
        assert_eq!(
            pass.load_ids(&mut Page::default(), &["bad"], |_| Err(Error::Server)),
            Err(Error::Server)
        );
    }

    #[test]
    fn a_slow_failed_first_item_never_heads_the_deferred_tail() {
        let pass = limited();
        let mut page = Page::default();
        pass.load_ids(&mut page, &["bad", "a", "b"], |id| {
            assert_eq!(id, "bad");
            Err(Error::Server)
        })
        .unwrap();
        assert!(page.messages.is_empty() && page.removed.is_empty());
        assert_eq!(pass.retry_search_ids(), ["bad"]);
        assert_eq!(pass.deferred_search_ids(), ["a", "b"]);
    }

    #[test]
    fn only_an_unthrottled_item_failure_is_queued_for_retry() {
        struct Unavailable;
        impl Transport for Unavailable {
            fn execute(&self, req: Request) -> Result<Response> {
                let retry_after = match req.url().path() {
                    "/v1.0/me/messages" | "/v1.0/me/messages/bad" => None,
                    "/v1.0/me/messages/throttled" => Some(42),
                    _ => panic!("unexpected request"),
                };
                Ok(Response {
                    status: 503,
                    retry_after,
                    body: vec![],
                })
            }
        }
        let client = Client {
            account: limited().account,
            transport: Unavailable,
            gmail_total: None,
            folder_ids: Default::default(),
            retry: crate::ContentRetry::Strict,
            window: None,
        };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let list = client.for_search(&cancel);
        assert_eq!(list.search("result", None, 20), Err(Error::Server));
        assert!(list.retry_search_ids().is_empty());
        let backoff = client.for_search(&cancel);
        assert_eq!(
            backoff.resume_search(&["throttled".into()]),
            Err(Error::RateLimited { retry_after: 42 })
        );
        assert!(backoff.retry_search_ids().is_empty());
        let retry = client.for_search(&cancel);
        let (page, _) = retry.resume_search(&["bad".into()]).unwrap();
        assert!(page.messages.is_empty() && page.removed.is_empty());
        assert_eq!(retry.retry_search_ids(), ["bad"]);
        cancel.store(true, std::sync::atomic::Ordering::Release);
        let cancelled = client.for_search(&cancel);
        assert_eq!(
            cancelled.resume_search(retry.retry_search_ids()),
            Err(Error::WindowClosed)
        );
        assert!(cancelled.retry_search_ids().is_empty());
    }

    #[test]
    fn a_later_fatal_error_discards_pending_retries_but_a_timeout_preserves_them() {
        for (failure, split) in [
            (Error::WindowClosed, true),
            (Error::Unauthorized, false),
            (Error::Forbidden, false),
            (Error::Offline, false),
            (Error::RateLimited { retry_after: 30 }, false),
            (Error::Protocol, false),
        ] {
            let mut pass = limited();
            pass.window = Some(Window::new());
            let mut page = Page::default();
            let loaded = pass.load_ids(&mut page, &["a", "bad", "b", "c"], |id| match id {
                "a" => Ok(Message::default()),
                "bad" => Err(Error::Server),
                _ => Err(failure),
            });
            if split {
                assert_eq!(loaded, Ok(()));
                assert_eq!(pass.deferred_search_ids(), ["b", "c"]);
                assert_eq!(pass.retry_search_ids(), ["bad"]);
            } else {
                assert_eq!(loaded, Err(failure));
                assert!(pass.deferred_search_ids().is_empty());
                assert!(pass.retry_search_ids().is_empty());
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
            pass.resume_search(&vec!["a".to_string(); MAX_SEARCH_IDS + 1]),
            Err(Error::Invalid)
        );
        assert_eq!(pass.resume_search(&["a\n".into()]), Err(Error::Protocol));
        pass.window = None;
        assert_eq!(pass.resume_search(&["a".into()]), Err(Error::Invalid));
    }
}
