mod delivery;
use super::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use spoke_model::{Account, Provider};
use spoke_sync::{Client, Error as Remote, RemoteDraft, Transport};
use zeroize::Zeroizing;

// Cursor and next have different lifetimes. For Gmail the continuation embeds
// the original history anchor. Graph uses individual streams per folder.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Stream {
    folder: String,
    cursor: Option<String>,
    next: Option<String>,
    rounds: u64,
}
#[derive(Default, Serialize, Deserialize)]
struct SyncState {
    streams: Vec<Stream>,
    turn: usize,
    discovered: i64,
}
#[derive(Default, Serialize, Deserialize)]
struct Search {
    query: String,
    next: Option<String>,
    hits: usize,
}
struct Lease<'a>(&'a Mutex<HashSet<String>>, String);
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Ok(mut busy) = self.0.lock() {
            busy.remove(&self.1);
        }
    }
}
fn identity(p: Provider, subject: &str) -> String {
    let scheme = if p == Provider::Gmail {
        "gmail"
    } else {
        "graph"
    };
    format!("{scheme}-{:x}", Sha256::digest(subject.as_bytes()))
}
fn temporary(e: Remote) -> bool {
    matches!(
        e,
        Remote::RateLimited { .. } | Remote::Server | Remote::Offline | Remote::Unauthorized
    )
}
impl Engine {
    pub(super) fn connect(
        &self,
        provider: Provider,
        token: String,
        expected: Option<String>,
        cancel: &Cancel,
    ) -> Result<Value> {
        check(cancel)?;
        let p = Client::profile(provider, token)?;
        let id = identity(provider, &p.id);
        if expected.as_ref().is_some_and(|e| *e != id) {
            return Err(Error::WrongAccount);
        }
        let mut s = self.lock()?;
        check(cancel)?;
        if expected.is_some() {
            s.store.mailbox(&id)?;
        }
        let a = Account {
            id: id.clone(),
            provider,
            email: p.email,
            name: p.name,
            signature: String::new(),
            aliases: vec![],
            sample: false,
        };
        s.store.register(a)?;
        let m = s.store.mailbox(&id)?;
        m.set("subject", &p.id)?;
        m.set("offline", &false)?;
        let profile = value(&m.account)?;
        s.changed(vec![]);
        Ok(profile)
    }
    pub(super) fn online(
        &self,
        id: &str,
        token: String,
        query: Option<String>,
        cancel: &Cancel,
    ) -> Result<Value> {
        let token = Zeroizing::new(token);
        let (account, generation, subject) = {
            let s = self.lock()?;
            let m = s.store.mailbox(id)?;
            if m.account.sample {
                return Err(Error::WrongAccount);
            }
            if m.get::<i64>("retryAfter")?.unwrap_or(0) > now() {
                return Err(Error::RateLimited);
            }
            let subject = m.get::<String>("subject")?.ok_or(Error::Unauthorized)?;
            if identity(m.account.provider, &subject) != id {
                return Err(Error::WrongAccount);
            }
            if !self
                .busy
                .lock()
                .map_err(|_| Error::Internal)?
                .insert(id.to_owned())
            {
                return Err(Error::Conflict);
            }
            (m.account.clone(), m.generation.clone(), subject)
        };
        let _lease = Lease(&self.busy, id.to_owned());
        let result = (|| {
            check(cancel)?;
            let client = Client::new_bound(account.clone(), token.to_string(), &subject)
                .map_err(|err| self.network_error(id, err))?;
            let failures = self
                .lock()?
                .store
                .mailbox(id)?
                .get::<u8>("contentFailures")?
                .unwrap_or_default();
            let client = if failures >= 2 && query.is_none() {
                client.skip_failing_content()
            } else {
                client
            };
            check(cancel)?;
            self.pull(&account, &client, query, cancel)
        })();
        let s = self.lock()?;
        let m = s.store.mailbox(id)?;
        if m.generation != generation {
            return Err(Error::WrongAccount);
        }
        m.set(
            "offline",
            &matches!(
                result,
                Err(Error::Offline | Error::Unauthorized | Error::Denied)
            ),
        )?;
        if result.is_ok() {
            m.clear("retryAfter")?;
        }
        if matches!(result, Err(Error::RateLimited))
            && m.get::<i64>("retryAfter")?.unwrap_or(0) < now()
        {
            m.set("retryAfter", &(now() + 60))?;
        }
        result
    }

    fn pull<T: Transport>(
        &self,
        a: &Account,
        client: &Client<T>,
        query: Option<String>,
        cancel: &Cancel,
    ) -> Result<Value> {
        let id = &a.id;
        let graph = a.provider == Provider::Graph;
        if let Some(q) = query {
            if q.trim().is_empty() || q.len() > 2048 {
                return Err(Error::Invalid);
            }
            let mut search = self
                .lock()?
                .store
                .mailbox(id)?
                .get::<Search>("remoteSearch")?
                .unwrap_or_default();
            if search.query != q || search.next.is_none() {
                search = Search {
                    query: q,
                    ..Default::default()
                };
            }
            let (page, coverage) = client
                .search_with_coverage(&search.query, search.next.as_deref(), 20)
                .map_err(|e| self.network_error(id, e))?;
            check(cancel)?;
            search.next = page.next.clone();
            search.hits += page.messages.len();
            let truncated = !coverage.is_complete();
            let more = search.next.is_some();
            let mut s = self.lock()?;
            let m = s.store.mailbox_mut(id)?;
            check(cancel)?;
            let touched = m.apply(
                &page,
                Some(("remoteSearch", &serde_json::to_string(&search)?)),
            )?;
            m.set("searchLimited", &truncated)?;
            let n = touched.len();
            if n > 0 {
                s.changed(
                    touched
                        .into_iter()
                        .map(|thread_id| ThreadKey {
                            account_id: id.clone(),
                            thread_id,
                        })
                        .collect(),
                )
            }
            return Ok(json!({"more":more,"changed":n,"incomplete":truncated||more}));
        }
        self.push(id, client, cancel)?;
        check(cancel)?;
        let mut cursor = self
            .lock()?
            .store
            .mailbox(id)?
            .get::<SyncState>("sync")?
            .unwrap_or_default();
        if cursor.streams.is_empty() {
            cursor.streams.push(Stream {
                folder: if graph { "inbox" } else { "all" }.into(),
                ..Default::default()
            });
        } else if graph && cursor.discovered + 3600 < now() {
            let folders = client.folders().map_err(|e| self.network_error(id, e))?;
            for folder in folders {
                if !cursor.streams.iter().any(|s| s.folder == folder.id) {
                    cursor.streams.push(Stream {
                        folder: folder.id,
                        ..Default::default()
                    })
                }
            }
            cursor.discovered = now();
        }
        check(cancel)?;
        let i = cursor.turn % cursor.streams.len();
        let stream = &mut cursor.streams[i];
        let fetched = if let Some(anchor) = stream.cursor.as_deref() {
            client.changes(&stream.folder, Some(anchor), stream.next.as_deref(), 16)
        } else {
            client.backfill(&stream.folder, stream.next.as_deref(), 12)
        };
        check(cancel)?;
        let page = match fetched {
            Ok(p) => p,
            Err(Remote::Expired) => {
                stream.cursor = None;
                stream.next = None;
                stream.rounds = 0;
                let s = self.lock()?;
                let m = s.store.mailbox(id)?;
                m.set("incomplete", &true)?;
                m.set("sync", &cursor)?;
                return Ok(json!({"more":true,"changed":0,"recovering":true}));
            }
            Err(Remote::RateLimited { retry_after }) => {
                self.lock()?
                    .store
                    .mailbox(id)?
                    .set("retryAfter", &(now() + retry_after.clamp(1, 86400) as i64))?;
                return Err(Error::RateLimited);
            }
            Err(e) => {
                if matches!(e, Remote::Server | Remote::Protocol | Remote::TooLarge) {
                    let state = self.lock()?;
                    let m = state.store.mailbox(id)?;
                    let failures = m
                        .get::<u8>("contentFailures")?
                        .unwrap_or(0)
                        .saturating_add(1);
                    m.set("contentFailures", &failures)?;
                    m.set("incomplete", &true)?;
                }
                return Err(e.into());
            }
        };
        if page.next.is_some() && stream.next == page.next {
            return Err(Error::Unavailable);
        }
        stream.next = page.next.clone();
        if stream.next.is_none() {
            stream.cursor = Some(page.cursor.clone().ok_or(Error::Unavailable)?);
            stream.rounds = stream.rounds.saturating_add(1);
        }
        cursor.turn = (i + 1) % cursor.streams.len();
        let more = (graph && cursor.discovered == 0)
            || cursor
                .streams
                .iter()
                .any(|s| s.cursor.is_none() || s.next.is_some())
            || cursor.turn != 0;
        let mut s = self.lock()?;
        check(cancel)?;
        let m = s.store.mailbox_mut(id)?;
        let touched = m.apply(&page, Some(("sync", &serde_json::to_string(&cursor)?)))?;
        let pending = m.pending_counts()?.0;
        m.set("incomplete", &more)?;
        m.clear("contentFailures")?;
        let n = touched.len();
        if n > 0 {
            s.changed(
                touched
                    .into_iter()
                    .map(|thread_id| ThreadKey {
                        account_id: id.clone(),
                        thread_id,
                    })
                    .collect(),
            )
        }
        Ok(json!({"more":more||pending>0,"changed":n}))
    }
}

#[cfg(test)]
mod tests;
