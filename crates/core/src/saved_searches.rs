//! A name only identifies a saved search inside one mailbox.
use super::*;

type Searches = BTreeMap<String, String>;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SavedSearch {
    name: String,
    query: String,
    account_ids: Vec<String>,
}

pub(super) fn rows(searches: Vec<(&str, Searches)>) -> Vec<SavedSearch> {
    let count = searches.len();
    let mut grouped = BTreeMap::<(String, String), Vec<String>>::new();
    for (id, entries) in searches {
        for entry in entries {
            grouped.entry(entry).or_default().push(id.to_owned());
        }
    }
    let mut result = Vec::new();
    for ((name, query), account_ids) in grouped {
        // A saved search in two of three mailboxes cannot use All accounts.
        if account_ids.len() == count {
            result.push(SavedSearch {
                name,
                query,
                account_ids,
            });
        } else {
            for id in account_ids {
                result.push(SavedSearch {
                    name: name.clone(),
                    query: query.clone(),
                    account_ids: vec![id],
                });
            }
        }
    }
    result
}

impl State {
    pub(super) fn saved_searches(
        &self,
        owner: Option<&str>,
        cancel: &Cancel,
    ) -> Result<Vec<SavedSearch>> {
        let mut searches = Vec::new();
        for m in self.boxes(owner)? {
            check(cancel)?;
            searches.push((
                m.account.id.as_str(),
                m.get::<Searches>("searches")?.unwrap_or_default(),
            ));
        }
        check(cancel)?;
        Ok(rows(searches))
    }

    pub(super) fn edit_saved_search(
        &self,
        account_ids: &[String],
        name: &str,
        query: &str,
        remove: bool,
    ) -> Result<()> {
        if name.trim().is_empty()
            || name.len() > 120
            || query.trim().is_empty()
            || account_ids.is_empty()
            || account_ids.iter().collect::<HashSet<_>>().len() != account_ids.len()
        {
            return Err(Error::Invalid);
        }
        if !remove {
            spoke_store::Filter::parse(query)?;
        }
        // The engine holds the store lock. Check every target before writing
        // any copy, including the current query for a delayed Remove action.
        let mut changes = Vec::new();
        for id in account_ids {
            let mailbox = self.store.mailbox(id)?;
            let mut items = mailbox.get::<Searches>("searches")?.unwrap_or_default();
            match items.get(name) {
                Some(value) if value != query => return Err(Error::Conflict),
                Some(_) if !remove => continue,
                Some(_) => {
                    items.remove(name);
                }
                None if remove => return Err(Error::Conflict),
                None => {
                    items.insert(name.to_owned(), query.to_owned());
                }
            }
            changes.push((mailbox, items));
        }
        // Mailboxes use separate databases. Callers reload after a storage
        // failure to show only the copies that actually exist.
        for (mailbox, items) in changes {
            mailbox.set("searches", &items)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_account_does_not_inherit_a_search_or_its_online_query() {
        let entries = Searches::from([("Bills".into(), "invoice".into())]);
        let choices = rows(vec![
            ("home", entries.clone()),
            ("work", entries),
            ("new", Searches::new()),
        ]);
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[0].account_ids, ["home"]);
        assert_eq!(choices[1].account_ids, ["work"]);
    }
}
