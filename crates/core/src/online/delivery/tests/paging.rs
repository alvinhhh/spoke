use super::*;

impl Fixture {
    fn checkpoint(&self, history: &str) {
        let page = Page {
            cursor: Some(history.into()),
            ..Default::default()
        };
        self.mailbox(|m| m.apply_sync(&page, "{}", true)).unwrap();
    }
}

impl Server {
    pub(super) fn gmail_sent_history(&mut self, request: &WireRequest) -> Reply {
        let param = |name: &str| {
            request
                .url()
                .query_pairs()
                .find(|(k, _)| k == name)
                .unwrap()
                .1
                .into_owned()
        };
        assert_eq!(param("labelId"), "SENT");
        self.sent_history.push(param("startHistoryId"));
        let hits = self
            .items
            .iter()
            .filter(|i| i.folder == "sent")
            .map(|i| json!({"message":{"id":i.gmail()["id"]}}))
            .collect::<Vec<_>>();
        let entries = if hits.is_empty() {
            vec![]
        } else {
            vec![json!({"id":"115","messagesAdded":hits})]
        };
        ok(json!({"history":entries,"historyId":"150"}))
    }

    pub(super) fn gmail_sent(&mut self, request: &WireRequest) -> Reply {
        let param = |name: &str| {
            request
                .url()
                .query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value)
        };
        let limit: usize = param("maxResults").unwrap().parse().unwrap();
        let offset = param("pageToken").map_or(0, |s| s.parse::<usize>().unwrap());
        let query = param("q");
        let filter = query
            .as_deref()
            .map(|q| q.strip_prefix("in:sent ").unwrap());
        let mut hits: Vec<_> = self.items.iter().filter(|i| i.folder == "sent").collect();
        if let Some(q) = filter {
            // Gmail indexes the replacement Message-ID, not the original header.
            let id = q.strip_prefix("rfc822msgid:").unwrap();
            hits.retain(|i| i.internet_id() == id);
        } else {
            self.sent_pages.push(offset);
        }
        hits.sort_by_key(|i| std::cmp::Reverse(i.gmail_at));
        let page = hits.iter().skip(offset).take(limit);
        let ids = page.map(|i| json!({"id": i.gmail()["id"]}));
        let mut result = json!({"messages": ids.collect::<Value>()});
        if offset + limit < hits.len() {
            result["nextPageToken"] = json!((offset + limit).to_string());
        }
        ok(result)
    }
}

#[test]
fn a_failed_lookup_keeps_the_original_gmail_send_in_the_retry_window() {
    lost_send(0, false);
}

#[test]
fn a_fast_device_clock_cannot_hide_an_accepted_gmail_send() {
    lost_send(600, false);
    lost_send(600, true);
}

fn lost_send(skew: i64, anchored: bool) {
    let mut f = Fixture::new(Provider::Gmail);
    let first = now() - 900;
    let draft = f.draft_at(first - 60);
    f.mailbox(|m| m.queue(&draft, first - 40)).unwrap();
    if anchored {
        f.checkpoint("101");
    }
    let job = f.mailbox(|m| m.claim(first)).unwrap().unwrap();
    f.server().mute = true;
    let result = f.client().send_from_checked(
        &job.sender,
        &job.draft,
        None,
        &job.internet_id,
        &Default::default(),
        || Ok(None::<SendOutcome>),
    );
    assert_eq!(result, Err(Remote::Ambiguous));
    f.mailbox(|m| m.settle(&job, SendOutcome::Unknown)).unwrap();

    {
        let mut server = f.server();
        server.mute = false;
        assert_eq!(server.sends(), 1);
        let sent = &mut server.items[0];
        sent.gmail_at = first - skew;
        let original = sent.internet_id().to_owned();
        assert_eq!(original, format!("<{}>", job.internet_id));
        sent.mime = sent.mime.replace(&original, "<rewritten@paper.example>");
        sent.mime
            .insert_str(0, &format!("X-Google-Original-Message-ID: {original}\r\n"));
        for n in 1..=11 {
            let mime = format!(
                "From: {ME}\r\nMessage-ID: <newer-{n}@paper.example>\r\n\r\nOther mail\r\n"
            );
            server.add("sent", mime);
            server.items.last_mut().unwrap().gmail_at = first - skew + 10 + n;
        }
    }

    // Advance the store clock past the five-minute allowance without sleeping.
    if anchored {
        f.checkpoint("120");
    }
    let later = first + 600;
    let back = f
        .mailbox(|m| m.abandon(&draft.id, &job.internet_id, true))
        .unwrap();
    f.mailbox(|m| m.queue(&back, later - 10)).unwrap();
    let retry = f.mailbox(|m| m.claim(later)).unwrap().unwrap();
    assert_eq!(retry.internet_id, job.internet_id);
    f.server().failure = Some(("messages", 503));
    let lookup = preflight(
        &f.client(),
        &retry,
        &Cancel::default(),
        &mut ReviewedMatches::new(),
    );
    assert!(matches!(lookup, Err(e) if temporary(e)));
    f.mailbox(|m| m.settle(&retry, SendOutcome::Retry { at: later + 20 }))
        .unwrap();
    f.server().failure = None;
    f.restart();

    f.push().unwrap();
    {
        let server = f.server();
        assert_eq!(retry.previous_attempt(), Some(first));
        assert_eq!(server.sends(), 1);
        if anchored {
            assert_eq!(server.sent_history, ["101"]);
            assert_eq!(server.sent_pages, [0]);
        } else {
            assert_eq!(server.sent_pages, [0, 0, 10]);
        }
        assert!(server.calls.iter().any(|c| c == "GET messages/m1v1"));
    }
    assert_eq!(f.state(), None);
    assert_eq!(f.mailbox(|m| m.drafts()), Ok(vec![]));
}

#[test]
fn long_gmail_lookups_survive_restarts_without_approving_a_partial_result() {
    for other_sent in [false, true] {
        let mut f = Fixture::new(Provider::Gmail);
        let draft = f.uploaded();
        let start = now() - 60;
        // Spoke finds the missing draft but receives no feed update.
        f.queue(&draft);
        f.server().change(if other_sent {
            Change::Sent
        } else {
            Change::Deleted
        });
        f.push().unwrap();
        let held = f.mailbox(|m| m.uncertain_sends()).unwrap().pop().unwrap();
        assert!(!held.submitted);
        f.mailbox(|m| m.abandon(&draft.id, &held.internet_id, true))
            .unwrap();
        f.mailbox(|m| m.queue_if_current(&draft, now() - 150, Some(draft.revision), true))
            .unwrap();
        {
            let mut server = f.server();
            if other_sent {
                let sent = &mut server.items[0];
                let old = sent.internet_id().to_owned();
                sent.mime = sent.mime.replace(&old, "<rewrite@mx.example>");
                sent.mime
                    .insert_str(0, &format!("X-Google-Original-Message-ID: {old}\r\n"));
                sent.gmail_at = start;
            }
            for n in 1..=120 {
                let mime = format!(
                    "From: {ME}\r\nMessage-ID: <newer-{n}@paper.example>\r\n\r\nOther mail\r\n"
                );
                server.add("sent", mime);
                server.items.last_mut().unwrap().gmail_at = start + n;
            }
        }
        for i in 0..3 {
            let time = now() - 100 + i * 20;
            let job = f.mailbox(|m| m.claim(time)).unwrap().unwrap();
            let Decision::Continue(candidate, checked) = preflight(
                &f.client(),
                &job,
                &Cancel::default(),
                &mut ReviewedMatches::new(),
            )
            .unwrap() else {
                panic!("partial evidence must not release a send")
            };
            assert_eq!(checked.len(), (i + 1) as usize * 32);
            f.mailbox(|m| m.continue_preflight(&job, candidate, &checked, time))
                .unwrap();
            assert_eq!(f.server().sends(), 0);
            assert_eq!(f.state().as_deref(), Some("queued"));
            assert!(f.mailbox(|m| m.claim(time + 1)).unwrap().is_none());
            f.restart();
        }
        f.push().unwrap();
        assert_eq!(f.state(), None);
        assert_eq!(f.server().sends(), usize::from(!other_sent));
    }
}

#[test]
fn one_failing_metadata_read_does_not_strand_the_queue_or_retry_the_first_send() {
    for status in [503, 429, 0] {
        let mut f = Fixture::new(Provider::Gmail);
        let first = f.draft();
        f.queue(&first);
        f.server().mute = true;
        assert!(f.push().is_err());
        f.server().mute = false;
        assert_eq!(f.state().as_deref(), Some("uncertain"));
        let second = f.draft();
        assert_ne!(first.id, second.id);
        f.queue(&second);
        f.server().failure = Some(("messages/m1v1", status));
        f.restart();
        let result = f.push();
        assert!(
            f.server()
                .calls
                .iter()
                .any(|call| call.ends_with("messages/m1v1"))
        );
        if status == 503 {
            assert!(result.is_ok());
            assert_eq!(f.server().sends(), 2);
        } else {
            assert!(result.is_err());
            assert_eq!(f.server().sends(), 1);
        }
        assert_eq!(f.mailbox(|m| m.uncertain_sends()).unwrap().len(), 1);
        f.server().failure = None;
        f.push().unwrap();
        assert_eq!(f.server().sends(), 2);
        assert!(f.mailbox(|m| m.uncertain_sends()).unwrap().is_empty());
    }
}

#[test]
fn draft_history_starts_before_upload_even_after_conflict_and_restart() {
    let mut f = Fixture::new(Provider::Gmail);
    f.checkpoint("101");
    let d = f.uploaded();
    f.checkpoint("110");
    f.queue(&d);
    f.server().change(Change::Restyled);
    f.push().unwrap();
    f.mailbox(|m| m.cancel(&d.id)).unwrap();
    f.mailbox(|m| m.keep_local(&d.id)).unwrap();
    f.server().change(Change::Sent);
    f.checkpoint("120");
    f.restart();
    f.queue(&d);
    {
        let mut server = f.server();
        let sent = &mut server.items[0];
        let original = sent.internet_id().to_owned();
        sent.mime = sent.mime.replace(&original, "<rewrite@mx.example>");
        sent.mime
            .insert_str(0, &format!("X-Google-Original-Message-ID: {original}\r\n"));
        sent.gmail_at = now() - 7200;
        for i in 0..11 {
            server.add(
                "sent",
                format!("From: {ME}\r\nMessage-ID: <{i}@paper.example>\r\n\r\nOther mail\r\n"),
            );
            server.items.last_mut().unwrap().gmail_at = now() - 3600 + i;
        }
    }
    f.push().unwrap();
    assert_eq!(f.server().sent_history, ["101"]);
    assert_eq!(f.server().sends(), 0);
    assert_eq!(f.state(), None);
}

#[test]
fn an_uncertain_send_keeps_the_final_page_of_negative_evidence_across_restarts() {
    let mut f = Fixture::new(Provider::Gmail);
    let d = f.draft();
    f.queue(&d);
    f.server().mute = true;
    assert!(f.push().is_err());
    let accepted = {
        let mut server = f.server();
        server.mute = false;
        let sent = server.items.pop().unwrap();
        for n in 0..32 {
            server.add(
                "sent",
                format!(
                    "From: {ME}\r\nMessage-ID: <other-{n}@paper.example>\r\n\r\nOther mail\r\n"
                ),
            );
        }
        sent
    };
    f.push().unwrap();
    let pending = f.mailbox(|m| m.uncertain_sends()).unwrap().pop().unwrap();
    assert_eq!(
        f.mailbox(|m| m.checked_uncertain(&pending))
            .unwrap()
            .checked
            .len(),
        32
    );
    f.restart();
    f.server().calls.clear();
    f.push().unwrap();
    assert!(
        !f.server()
            .calls
            .iter()
            .any(|c| c.starts_with("GET messages/"))
    );
    assert_eq!(f.state().as_deref(), Some("uncertain"));
    f.server().items.push(accepted);
    f.push().unwrap();
    assert_eq!(f.server().sends(), 0);
    assert_eq!(f.state(), None);
}
