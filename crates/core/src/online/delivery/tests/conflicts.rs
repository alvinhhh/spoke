use super::*;

#[test]
fn keeping_local_still_checks_whether_the_other_client_sent_its_version() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Sent {
        BeforeKeeping,
        AfterKeeping,
        ReportedByFeed,
    }

    for edit in [Change::Restyled, Change::Rewritten] {
        for sent in [
            Sent::BeforeKeeping,
            Sent::AfterKeeping,
            Sent::ReportedByFeed,
        ] {
            each(|mut f| {
                let case = format!("{:?} {edit:?} {sent:?}", f.account.provider);
                let draft = f.uploaded();
                f.queue(&draft);
                f.server().change(edit);
                f.push().unwrap();
                assert_eq!(f.state().as_deref(), Some("failed"), "{case}");
                assert_eq!(f.mailbox(|m| m.cancel(&draft.id)), Ok(draft.clone()));
                assert_eq!(f.trouble().as_deref(), Some("conflict"), "{case}");

                if sent == Sent::BeforeKeeping {
                    f.server().change(Change::Sent);
                }
                assert_eq!(f.mailbox(|m| m.keep_local(&draft.id)), Ok(draft.clone()));
                if sent != Sent::BeforeKeeping {
                    f.server().change(Change::Sent);
                }
                let theirs = f.server().items.clone();
                f.restart();
                f.queue(&draft);
                if sent == Sent::ReportedByFeed {
                    f.hear(true);
                }
                f.push().unwrap();
                f.restart();
                f.push().unwrap();
                assert_eq!(f.server().sends(), 0, "{case}");
                assert_eq!(f.server().items, theirs, "{case}");
                if edit == Change::Restyled {
                    assert_eq!(f.state(), None, "{case}");
                    assert_eq!(f.mailbox(|m| m.drafts()), Ok(vec![]), "{case}");
                } else {
                    assert_eq!(f.state().as_deref(), Some("uncertain"), "{case}");
                    let held = f.mailbox(|m| m.uncertain_sends()).unwrap().pop().unwrap();
                    assert!(!held.submitted, "{case}");
                    let back = f.mailbox(|m| m.abandon(&draft.id, &held.internet_id, true));
                    assert_eq!(back, Ok(draft), "{case}");
                }
            });
        }
    }
}
