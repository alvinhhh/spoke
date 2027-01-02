//! Overlap two raw message GETs without changing the order in which the page
//! admits attachments, records removals, or verifies provider metadata.
use super::*;
use crate::coverage::Budget;
use std::{sync::mpsc::sync_channel, thread};

// An item-level failure must not hide a provider-wide stop from its sibling.
fn stop(a: Option<&Error>, b: Option<&Error>) -> Result<()> {
    let errors = [a, b].into_iter().flatten();
    if let Some(retry_after) = errors
        .clone()
        .filter_map(|e| match e {
            Error::RateLimited { retry_after } => Some(*retry_after),
            _ => None,
        })
        .max()
    {
        return Err(Error::RateLimited { retry_after });
    }
    for error in errors {
        if matches!(
            error,
            Error::Unauthorized | Error::AccountMismatch | Error::WindowClosed
        ) {
            return Err(*error);
        }
    }
    Ok(())
}

impl<T: Transport> Client<T> {
    pub(super) fn can_pair_reads(&self, count: usize) -> bool {
        // A transfer that failed repeatedly gets one independent attempt
        // before we accept headers alone. Don't leave that response idle
        // while another message is still being read.
        count > 1
            && matches!(self.retry, ContentRetry::Strict | ContentRetry::Arrivals)
            && self.window.is_none()
            && self.transport.concurrent_reads()
    }

    /// One worker per page. Only the second GET in each pair runs there.
    /// Metadata and parsing stay here, so a slow read can never fan out to the
    /// rest of the page. A streaming transport hands back an unread response.
    pub(super) fn download_page<'a, C, M: Into<Option<Message>>>(
        &self,
        page: &mut Page,
        ids: &[&'a str],
        mut prepare: impl FnMut(&'a str) -> Result<Option<(Request, C)>>,
        mut finish: impl FnMut(&'a str, C, Result<Option<Vec<u8>>>) -> Result<M>,
    ) -> Result<()> {
        let transport = &self.transport;
        thread::scope(|scope| {
            let (requests, work) = sync_channel::<Request>(0);
            let (ready, replies) = sync_channel(0);
            let helper = thread::Builder::new().spawn_scoped(scope, move || {
                for request in work {
                    if ready.send(transport.prefetch_content(request)).is_err() {
                        break;
                    }
                }
            });
            let mut budget = Budget::default();
            // A verified cache hit needs neither a body nor an attachment
            // budget slot. Keep pairing the remaining requests in page order.
            let mut requests_needed = ids
                .iter()
                .copied()
                .filter_map(|id| prepare(id).transpose().map(|result| (id, result)));
            while let Some((id, prepared)) = requests_needed.next() {
                let (request, context) = match prepared {
                    Ok(prepared) => prepared,
                    Err(e) => {
                        budget.add(page, id, Err::<M, _>(e))?;
                        continue;
                    }
                };
                let next = if helper.is_ok() {
                    requests_needed.next()
                } else {
                    None
                };
                let Some((other, prepared)) = next else {
                    budget.add(
                        page,
                        id,
                        finish(id, context, transport.read_content(request)),
                    )?;
                    continue;
                };
                let (mut ahead, other_context) = match prepared {
                    Ok(prepared) => prepared,
                    Err(Error::NotFound) => {
                        budget.add(
                            page,
                            id,
                            finish(id, context, transport.read_content(request)),
                        )?;
                        page.removed.push(other.to_owned());
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                // A streaming reply's timeout continues while the first
                // message is being read. Give it time to drain even if that
                // read stalls, leaving the rest of the wake for headers.
                if self.retry == ContentRetry::Arrivals
                    && let Some(until) = ahead.content_deadline
                {
                    let grace = std::time::Duration::from_secs(2);
                    let extra = transport.background_deadline().map_or(grace, |end| {
                        grace.min(end.saturating_duration_since(until) / 2)
                    });
                    ahead.content_deadline = Some(until + extra);
                }
                requests.send(ahead).map_err(|_| Error::Offline)?;
                let first = transport.read_content(request);
                let second = replies.recv().map_err(|_| Error::Offline)?;
                stop(first.as_ref().err(), second.as_ref().err())?;
                let second =
                    if self.retry == ContentRetry::Arrivals && !matches!(first, Ok(Some(_))) {
                        // No first buffer to retain. Drain the healthy sibling
                        // before a potentially slow fallback request.
                        let body = second.and_then(|read| read());
                        stop(first.as_ref().err(), body.as_ref().err())?;
                        budget.add(page, id, finish(id, context, first))?;
                        body
                    } else {
                        budget.add(page, id, finish(id, context, first))?;
                        second.and_then(|read| read())
                    };
                budget.add(page, other, finish(other, other_context, second))?;
            }
            Ok(())
        })
    }
}
