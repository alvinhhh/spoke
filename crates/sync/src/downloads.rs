//! Overlap two raw message GETs without changing the order in which the page
//! admits attachments, records removals, or verifies provider metadata.
use super::*;
use crate::coverage::Budget;
use std::{
    sync::mpsc::sync_channel,
    thread,
    time::{Duration, Instant},
};

// A raw transfer that used its entire allowance can still be verified with
// a separate metadata GET. An early disconnect must remain a failed read.
fn timed_body(
    result: Result<Option<Vec<u8>>>,
    deadline: Option<Instant>,
    now: Instant,
) -> Result<Option<Vec<u8>>> {
    match result {
        Err(Error::Offline) if deadline.is_some_and(|end| end <= now) => Ok(None),
        other => other,
    }
}

// Receiving the response can fail well before the consumer is ready to
// drain it. Judge that failure at the time it reached the worker.
fn drain_body(
    response: Result<impl FnOnce() -> Result<Option<Vec<u8>>>>,
    end: Option<Instant>,
    received: Instant,
) -> Result<Option<Vec<u8>>> {
    match response {
        Ok(read) => timed_body(read(), end, Instant::now()),
        Err(e) => timed_body(Err(e), end, received),
    }
}

// An item-level failure must not hide a provider-wide stop from its sibling.
fn stop(a: Option<&Error>, b: Option<&Error>, gmail_wake: bool) -> Result<()> {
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
        if matches!(error, Error::Unauthorized | Error::AccountMismatch)
            || (!gmail_wake && *error == Error::WindowClosed)
        {
            return Err(*error);
        }
    }
    let closed = [a, b]
        .into_iter()
        .filter(|e| matches!(e, Some(Error::WindowClosed)))
        .count();
    // A pair can stop before either completion callback runs. One closed
    // window means its sibling already attempted a transfer.
    if closed == 1 && gmail_wake {
        return Err(Error::Offline);
    }
    if closed > 0 {
        return Err(Error::WindowClosed);
    }
    Ok(())
}

impl<T: Transport> Client<T> {
    // The second response stays on its connection until the first buffer
    // is released. Start the clocks at dispatch, after any cache probes.
    fn listing_deadlines(
        &self,
        request: &mut Request,
        ahead: Option<&mut Request>,
    ) -> (Option<Instant>, Option<Instant>) {
        if self.account.provider != Provider::Gmail
            || self.retry != ContentRetry::Strict
            || self.window.is_some()
        {
            return (None, None);
        }
        let now = Instant::now();
        let mut first = now + gmail::IMPORT_BODY;
        let mut second = first + gmail::IMPORT_BODY;
        if let Some(wake) = self.transport.background_deadline() {
            let reserve = Duration::from_secs(2).min(wake.saturating_duration_since(now) / 3);
            second = second.min(wake - reserve);
            let drain = if ahead.is_some() {
                Duration::from_secs(2).min(second.saturating_duration_since(now) / 3)
            } else {
                Duration::ZERO
            };
            first = first.min(second - drain);
        }
        request.content_deadline = Some(first);
        let queued = ahead.map(|next| {
            next.content_deadline = Some(second);
            second
        });
        (Some(first), queued)
    }

    pub(super) fn read_page_body(&self, mut request: Request) -> Result<Option<Vec<u8>>> {
        let (end, _) = self.listing_deadlines(&mut request, None);
        timed_body(self.transport.read_content(request), end, Instant::now())
    }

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
        let gmail_wake =
            self.account.provider == Provider::Gmail && transport.background_deadline().is_some();
        thread::scope(|scope| {
            let (requests, work) = sync_channel::<Request>(0);
            let (ready, replies) = sync_channel(0);
            let helper = thread::Builder::new().spawn_scoped(scope, move || {
                for request in work {
                    let response = transport.prefetch_content(request);
                    if ready.send((response, Instant::now())).is_err() {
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
                let (mut request, context) = match prepared {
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
                    budget.add(page, id, finish(id, context, self.read_page_body(request)))?;
                    continue;
                };
                let (mut ahead, other_context) = match prepared {
                    Ok(prepared) => prepared,
                    Err(Error::NotFound) => {
                        budget.add(page, id, finish(id, context, self.read_page_body(request)))?;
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
                    let grace = Duration::from_secs(2);
                    let extra = transport.background_deadline().map_or(grace, |end| {
                        grace.min(end.saturating_duration_since(until) / 2)
                    });
                    ahead.content_deadline = Some(until + extra);
                }
                let (first_end, end) = self.listing_deadlines(&mut request, Some(&mut ahead));
                requests.send(ahead).map_err(|_| Error::Offline)?;
                let first = timed_body(transport.read_content(request), first_end, Instant::now());
                let (second, received) = replies.recv().map_err(|_| Error::Offline)?;
                stop(first.as_ref().err(), second.as_ref().err(), gmail_wake)?;
                let drain = || drain_body(second, end, received);
                let fallback = match first {
                    Ok(Some(_)) => false,
                    Ok(None) => end.is_some() || self.retry == ContentRetry::Arrivals,
                    Err(_) => self.retry == ContentRetry::Arrivals,
                };
                let second = if fallback {
                    // No first buffer to retain. Drain the healthy sibling
                    // before a potentially slow fallback request.
                    let body = drain();
                    stop(first.as_ref().err(), body.as_ref().err(), gmail_wake)?;
                    budget.add(page, id, finish(id, context, first))?;
                    body
                } else {
                    budget.add(page, id, finish(id, context, first))?;
                    drain()
                };
                budget.add(page, other, finish(other, other_context, second))?;
            }
            Ok(())
        })
    }
}

#[test]
fn a_prefetch_disconnect_does_not_become_a_timeout_while_waiting_to_drain() {
    let end = Instant::now();
    type Read = fn() -> Result<Option<Vec<u8>>>;
    let failed: Result<Read> = Err(Error::Offline);
    assert_eq!(
        drain_body(failed, Some(end), end - Duration::from_secs(1)),
        Err(Error::Offline)
    );
    assert_eq!(drain_body(failed, Some(end), end), Ok(None));
    assert_eq!(
        drain_body(Ok(|| Err(Error::Offline)), Some(end), end),
        Ok(None)
    );
}

#[test]
fn a_body_deadline_can_request_headers_but_never_clear_a_provider_stop() {
    let end = Instant::now();
    let limit = Some(end);
    assert_eq!(timed_body(Err(Error::Offline), limit, end), Ok(None));
    assert_eq!(
        timed_body(Err(Error::Offline), limit, end - Duration::from_millis(1)),
        Err(Error::Offline)
    );
    assert_eq!(
        timed_body(Err(Error::Offline), None, end),
        Err(Error::Offline)
    );
    for error in [
        Error::Unauthorized,
        Error::Forbidden,
        Error::AccountMismatch,
        Error::WindowClosed,
        Error::RateLimited { retry_after: 90 },
        Error::NotFound,
        Error::Server,
    ] {
        assert_eq!(timed_body(Err(error), limit, end), Err(error));
    }
    let bytes = Ok(Some(vec![12, 34]));
    assert_eq!(timed_body(bytes.clone(), limit, end), bytes);
}
