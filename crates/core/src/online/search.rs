//! Translate the same literal filter tree used by the encrypted index. The
//! provider supplies candidates. Every row shown still goes through local FTS.
use super::*;
use spoke_store::{Filter, SearchField};
use spoke_sync::{Coverage, MessageFilter};

#[cfg(test)]
mod backfill;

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
    let (generation, mut search) = {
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
        )
    };
    let was_incomplete = search.limited || search.next.is_some();
    let different_query = search.query != query;
    if different_query || search.next.is_none() {
        search = Search {
            query,
            ..Default::default()
        };
    }
    let plan = Plan::new(account.provider, &search.query)?;
    loop {
        check(cancel)?;
        let result = plan.fetch(client, search.next.as_deref());
        let mut state = engine.lock()?;
        let m = state.store.mailbox_mut(id)?;
        // Re-adding an account reuses its ID. Even a page containing only
        // removals, a continuation or a throttle belongs to the old store.
        if m.generation != generation {
            return Err(Error::WrongAccount);
        }
        let (page, coverage) = match result {
            Err(Remote::Expired) if search.next.is_some() => {
                // Retry once from the start. Keep the previous checkpoint
                // until a replacement page is committed.
                search.next = None;
                search.hits = 0;
                search.limited = false;
                continue;
            }
            Err(err) => {
                if matches!(err, Remote::RateLimited { .. }) {
                    let _ = m.set("retryAfter", &delivery::retry_at(err));
                }
                return Err(err.into());
            }
            Ok(page) => page,
        };
        check(cancel)?;
        search.next = page.next.clone();
        search.hits = search.hits.saturating_add(page.messages.len());
        search.limited |= !coverage.is_complete();
        let more = search.next.is_some();
        let incomplete = search.limited || more;
        // Merge candidates into the normal index without advancing backfill.
        let touched = m.apply(
            &page,
            Some(("remoteSearch", &serde_json::to_string(&search)?)),
        )?;
        let n = touched.len();
        // Even an empty last page can resolve a coverage warning.
        if n > 0 || was_incomplete != incomplete || (different_query && was_incomplete) {
            let keys = touched.into_iter().map(|tid| key(m, &tid)).collect();
            state.changed(keys);
        }
        return Ok(json!({"more":more,"changed":n,"incomplete":incomplete}));
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Match {
    Text(String),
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
            // Keep KQL and OData distinct. Mixed searches use KQL candidates,
            // then the local date, flag and folder conditions on each message.
            limited |= filter.after.is_some()
                || filter.before.is_some()
                || filter.starred
                || filter.unread
                || folder.is_some();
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
            criteria: Match::Text(text),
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
