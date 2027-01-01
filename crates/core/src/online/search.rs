//! Translate the same literal filter tree used by the encrypted index. The
//! provider supplies candidates. Missing bodies stay distinct from local hits.
use super::*;
use spoke_store::{Filter, SearchField};
use spoke_sync::{Coverage, MessageFilter};

#[cfg(test)]
mod backfill;

impl Search {
    fn has_more(&self) -> bool {
        self.next.is_some() || !self.deferred.is_empty() || !self.retry.is_empty()
    }

    // An item may show up again if the listing changes between pages.
    // Cap the retry queue at one page even during a service outage.
    fn remember_failures(&mut self, page: &spoke_model::Page, failed: &[String]) {
        self.retry
            .retain(|id| !page.messages.iter().any(|m| &m.id == id) && !page.removed.contains(id));
        for id in failed {
            if self.retry.contains(id) {
                continue;
            }
            if self.retry.len() == spoke_sync::MAX_SEARCH_IDS {
                self.limited = true;
                break;
            }
            self.retry.push(id.clone());
        }
    }
}

pub(super) fn pull<T: Transport>(
    engine: &Engine,
    account: &Account,
    client: &Client<T>,
    query: String,
    cancel: &Cancel,
) -> Result<Value> {
    if query.trim().is_empty() || query.len() > 2048 {
        return Err(Error::Invalid);
    }
    let id = &account.id;
    let (generation, mut search, pending) = {
        let state = engine.lock()?;
        let m = state.store.mailbox(id)?;
        if m.account.provider != account.provider
            || m.account.sample
            || !m.account.email.eq_ignore_ascii_case(&account.email)
        {
            return Err(Error::WrongAccount);
        }
        (
            m.generation.clone(),
            m.get::<Search>("remoteSearch")?.unwrap_or_default(),
            m.pending_search_hits()?,
        )
    };
    let was_incomplete = search.limited || search.has_more() || pending;
    let plan = Plan::new(account.provider, &query)?;
    // Older versions started a mailbox-wide text search even with folder:.
    // Never resume that collection for a now folder-specific request.
    let folder = match &plan.criteria {
        Match::FolderText { folder, .. } => Some(folder.clone()),
        _ => None,
    };
    let different_query = search.query != query || search.folder != folder;
    if different_query || !search.has_more() {
        search = Search {
            query,
            folder,
            ..Default::default()
        };
    }
    loop {
        check(cancel)?;
        // A successful provider search can identify a message even if its
        // body transfer fails. Fetch the headers in the same request cycle.
        // A failed list, missing identity or throttle still stops this page.
        let pass = client.for_search(cancel.as_ref());
        // Read new matches before spending another request on a failing item.
        let retrying =
            search.deferred.is_empty() && search.next.is_none() && !search.retry.is_empty();
        let resuming = retrying || !search.deferred.is_empty();
        let result = if retrying {
            pass.resume_search(&search.retry)
        } else if resuming {
            pass.resume_search(&search.deferred)
        } else {
            plan.fetch(&pass, search.next.as_deref())
        };
        let mut state = engine.lock()?;
        let m = state.store.mailbox_mut(id)?;
        // Re-adding an account reuses its ID. Even a page containing only
        // removals, a continuation or a throttle belongs to the old store.
        if m.generation != generation {
            return Err(Error::WrongAccount);
        }
        if let Err(err @ Remote::RateLimited { .. }) = result {
            // A cancelled request still counts against this mailbox's quota.
            let _ = m.set("retryAfter", &delivery::retry_at(err));
        }
        check(cancel)?;
        let (mut page, coverage) = match result {
            Err(Remote::Expired) if !resuming && search.next.is_some() => {
                // Retry once from the start. Keep the previous checkpoint
                // until a replacement page is committed.
                search.next = None;
                search.retry.clear();
                search.hits = 0;
                search.limited = false;
                continue;
            }
            Err(Remote::WindowClosed) => return Err(Error::Offline),
            Err(err) => return Err(err.into()),
            Ok(page) => page,
        };
        check(cancel)?;
        let append = search.has_more();
        if !resuming {
            search.next = page.next.take();
        }
        if retrying {
            // Only unattempted items survive. Repeated server failures leave
            // a visible gap until the user runs a fresh search.
            search.limited |= !pass.retry_search_ids().is_empty();
            search.retry = pass.deferred_search_ids().to_vec();
        } else {
            search.remember_failures(&page, pass.retry_search_ids());
            search.deferred = pass.deferred_search_ids().to_vec();
        }
        search.hits = search.hits.saturating_add(page.messages.len());
        if coverage.unavailable != 0 {
            // A failed download of an already indexed revision adds no new
            // content. Leave it intact, including any pending local actions.
            // Count it as a provider hit without reindexing large messages.
            let mut incoming = Vec::with_capacity(page.messages.len());
            for message in page.messages {
                check(cancel)?;
                if !cached_revision(m, &message)? {
                    incoming.push(message);
                }
            }
            page.messages = incoming;
        }
        // Missing bodies are tracked by the store and may be recovered
        // outside this search. Provider caps and skipped IDs remain incomplete.
        search.limited |= coverage.limited;
        let more = search.has_more();
        // Merge candidates into the normal index without advancing backfill.
        // Outlook skips revisions already cached by search. Use the same
        // boundary as the Inbox scan, including during an unfinished import.
        let graph = account.provider == Provider::Graph;
        let feed = if graph && !page.messages.is_empty() {
            m.get::<SyncState>("sync")?.map(|s| s.inbox_boundary())
        } else {
            None
        };
        let mut changes =
            m.apply_search_changes(&page, &serde_json::to_string(&search)?, append)?;
        let n = changes.threads.len();
        let incomplete = search.limited || more || m.pending_search_hits()?;
        // Even an empty replacement can retire an unverified provider hit
        // while both old and new searches have incomplete coverage.
        if n > 0 || was_incomplete != incomplete || (!append && was_incomplete) {
            let keys = changes
                .threads
                .into_iter()
                .map(|tid| key(m, &tid))
                .collect();
            let version = state.version.load(Ordering::Relaxed) + 1;
            if graph {
                changes
                    .arrivals
                    .retain(|hit| feed.as_ref().is_some_and(|f| f(hit.at)));
                state
                    .arrivals
                    .record(id, version, changes.arrivals, &page.removed);
            } else {
                state.arrivals.await_history(id, version, changes.arrivals);
            }
            state.changed(keys);
        }
        let mut result = json!({"more":more,"changed":n,"incomplete":incomplete});
        if search.limited {
            result["limited"] = Value::Bool(true);
        }
        return Ok(result);
    }
}

fn cached_revision(m: &Mailbox, candidate: &spoke_model::Message) -> Result<bool> {
    if !spoke_sync::body_unavailable(candidate)
        || candidate.revision.is_empty()
        || candidate.account_id != m.account.id
        || candidate.folder == "drafts"
    {
        return Ok(false);
    }
    let prior = match m.message(&candidate.id) {
        Ok(prior) => prior,
        Err(spoke_store::Error::Unavailable) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    Ok(prior.account_id == candidate.account_id
        && prior.id == candidate.id
        && prior.thread_id == candidate.thread_id
        && prior.revision == candidate.revision
        && (candidate.internet_id.is_empty() || candidate.internet_id == prior.internet_id)
        && prior.folder != "drafts"
        && !spoke_sync::body_unavailable(&prior))
}

#[derive(Debug, PartialEq, Eq)]
enum Match {
    Text(String),
    FolderText { folder: String, query: String },
    Structured(MessageFilter),
    Local,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Plan {
    criteria: Match,
    limited: bool,
}

impl Plan {
    pub(super) fn new(provider: Provider, query: &str) -> Result<Self> {
        let filter = Filter::parse(query)?;
        let graph = provider == Provider::Graph;
        let by_folder = filter.folder.is_some();
        let folder = filter.folder.filter(|name| {
            matches!(
                name.as_str(),
                "inbox" | "archive" | "trash" | "sent" | "drafts" | "spam"
            )
        });
        let mut limited = filter.label.is_some() || (by_folder && folder.is_none());
        let mut terms = Vec::new();
        for (field, word) in &filter.text {
            // A backslash has different escaping rules across the providers.
            // Never let it terminate a quoted phrase or introduce an operator.
            if word.contains('\\') {
                limited = true;
                continue;
            }
            let term = if word
                .chars()
                .all(|c| c.is_alphanumeric() || "@._".contains(c))
                && !matches!(
                    word.to_ascii_uppercase().as_str(),
                    "AND" | "OR" | "NOT" | "NEAR" | "ONEAR" | "AROUND" | "XRANK"
                ) {
                word.clone()
            } else {
                format!("\"{word}\"")
            };
            let part = match field {
                SearchField::Any => term,
                SearchField::Sender => format!("from:{term}"),
                SearchField::Recipients if graph => format!("recipients:{term}"),
                SearchField::Recipients => format!("{{to:{term} cc:{term}}}"),
                SearchField::Subject => format!("subject:{term}"),
                SearchField::Filename if graph => format!("attachment:{term}"),
                SearchField::Filename => format!("filename:{term}"),
            };
            terms.push(part);
        }
        let mut search_folder = None;
        if graph && terms.is_empty() {
            let selectors = MessageFilter {
                after: filter.after,
                before: filter.before,
                files: filter.files,
                unread: filter.unread,
                starred: filter.starred,
                folder,
            };
            if selectors != MessageFilter::default() {
                return Ok(Self {
                    criteria: Match::Structured(selectors),
                    limited,
                });
            }
        } else if graph {
            // Select the folder by path. Date and flag filters still run
            // locally since Graph does not combine KQL with an OData filter.
            search_folder = folder;
            limited |= filter.after.is_some()
                || filter.before.is_some()
                || filter.starred
                || filter.unread;
            if filter.files {
                terms.push("hasAttachments:true".into());
            }
        } else if provider == Provider::Gmail {
            if let Some(after) = filter.after {
                if after > 0 {
                    terms.push(format!("after:{}", after - 1));
                } else {
                    limited = true;
                }
            }
            if let Some(before) = filter.before {
                if before > 0 {
                    terms.push(format!("before:{before}"));
                } else {
                    limited = true;
                }
            }
            if filter.files {
                terms.push("has:attachment".into());
            }
            if filter.unread {
                terms.push("is:unread".into());
            }
            if filter.starred {
                terms.push("is:starred".into());
            }
            if let Some(folder) = folder {
                terms.push(format!("in:{folder}"));
            }
        }
        if terms.is_empty() {
            return Ok(Self {
                criteria: Match::Local,
                limited: true,
            });
        }
        let text = terms.join(if graph { " AND " } else { " " });
        if text.len() > 4096 {
            return Err(Error::Invalid);
        }
        Ok(Self {
            criteria: match search_folder {
                Some(folder) => Match::FolderText {
                    folder,
                    query: text,
                },
                None => Match::Text(text),
            },
            limited,
        })
    }

    pub(super) fn fetch<T: Transport>(
        &self,
        client: &Client<T>,
        next: Option<&str>,
    ) -> spoke_sync::Result<(model::Page, Coverage)> {
        let (page, mut coverage) = match &self.criteria {
            Match::Local => (model::Page::default(), Coverage::default()),
            Match::Structured(filter) => client.filtered(filter, next, 20)?,
            Match::Text(query) => client.search_with_coverage(query, next, 20)?,
            Match::FolderText { folder, query } => {
                client.search_collection(query, Some(folder), next, 20)?
            }
        };
        coverage.limited |= self.limited;
        Ok((page, coverage))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Provider::{Gmail, Graph};

    #[test]
    fn providers_receive_only_the_literals_even_when_local_related_search_is_on() {
        for provider in [Gmail, Graph] {
            assert_eq!(
                Plan::new(provider, "is:related from:maya flight receipts").unwrap(),
                Plan::new(provider, "from:maya flight receipts").unwrap()
            );
            assert_eq!(
                Plan::new(provider, "is:related").unwrap().criteria,
                Match::Local
            );
        }
    }

    #[test]
    fn graph_keeps_phrases_distinct_from_separate_terms() {
        for (input, expected) in [
            ("filing renewal", "filing AND renewal"),
            (r#""filing renewal""#, r#""filing renewal""#),
            ("filing OR renewal", r#"filing AND "OR" AND renewal"#),
        ] {
            let plan = Plan::new(Graph, input).unwrap();
            assert_eq!(plan.criteria, Match::Text(expected.into()));
            assert!(!plan.limited);
        }
    }

    #[test]
    fn translates_aliases_to_native_search_and_keeps_local_labels_on_device() {
        let input = r#"sender:maya@shop.test recipient:alex subject:"filing renewal" file:report.pdf has:attachments label:"secret project""#;
        let Plan { criteria, limited } = Plan::new(Gmail, input).unwrap();
        assert!(limited);
        assert_eq!(criteria,Match::Text(r#"from:maya@shop.test {to:alex cc:alex} subject:"filing renewal" filename:report.pdf has:attachment"#.into()));
        let Plan { criteria, limited } = Plan::new(Graph, input).unwrap();
        assert!(limited);
        assert_eq!(criteria,Match::Text(r#"from:maya@shop.test AND recipients:alex AND subject:"filing renewal" AND attachment:report.pdf AND hasAttachments:true"#.into()));
        for provider in [Gmail, Graph] {
            assert_eq!(
                Plan::new(provider, "label:private").unwrap().criteria,
                Match::Local
            );
            assert_eq!(
                Plan::new(provider, "folder:private").unwrap().criteria,
                Match::Local
            );
        }
    }

    #[test]
    fn text_is_scoped_to_each_graph_folder_before_the_service_limit() {
        for folder in ["archive", "inbox", "sent", "spam", "drafts", "trash"] {
            let query = format!("renewal in:{folder} has:attachment");
            let plan = Plan::new(Graph, &query).unwrap();
            assert_eq!(
                plan.criteria,
                Match::FolderText {
                    folder: folder.to_owned(),
                    query: "renewal AND hasAttachments:true".into(),
                }
            );
            assert!(!plan.limited);
        }
        let unknown = Plan::new(Graph, "renewal folder:private").unwrap();
        assert!(unknown.limited);
        assert_eq!(unknown.criteria, Match::Text("renewal".into()));
        let mixed = Plan::new(Graph, "renewal folder:archive is:unread").unwrap();
        assert!(mixed.limited);
        assert!(matches!(mixed.criteria, Match::FolderText { .. }));
    }

    #[test]
    fn utc_days_use_inclusive_start_and_exclusive_end_across_providers() {
        let query = "date:2024-01-01 is:unread is:starred folder:inbox";
        assert_eq!(
            Plan::new(Gmail, query).unwrap(),
            Plan {
                criteria: Match::Text(
                    "after:1704067199 before:1704153600 is:unread is:starred in:inbox".into()
                ),
                limited: false
            }
        );
        assert_eq!(
            Plan::new(Graph, query).unwrap(),
            Plan {
                criteria: Match::Structured(MessageFilter {
                    after: Some(1704067200),
                    before: Some(1704153600),
                    folder: Some("inbox".into()),
                    unread: true,
                    starred: true,
                    files: false
                }),
                limited: false
            }
        );
        assert!(Plan::new(Gmail, "after:2026-04-31").is_err());
        let mixed = Plan::new(Graph, "renewal date:2024-01-01 is:unread").unwrap();
        assert!(mixed.limited);
        assert_eq!(mixed.criteria, Match::Text("renewal".into()));
    }

    #[test]
    fn literal_operators_do_not_change_the_scope() {
        for provider in [Gmail, Graph] {
            let Plan { criteria, .. } = Plan::new(provider, "OR").unwrap();
            assert_eq!(criteria, Match::Text("\"OR\"".into()));
            let Plan { criteria, .. } = Plan::new(provider, "other:hidden").unwrap();
            assert_eq!(criteria, Match::Text("\"other:hidden\"".into()));
            let Plan { criteria, limited } = Plan::new(provider, r"subject:\fake").unwrap();
            assert_eq!(criteria, Match::Local);
            assert!(limited);
            assert!(Plan::new(provider, "to:alice\nsubject:private").is_err());
        }
    }
}
