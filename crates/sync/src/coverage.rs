//! Mail whose content cannot be loaded, and what a result leaves out.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use spoke_model::{Message, Page};

/// Marks a message that has headers and state but no body or attachments.
/// A Graph category with this name is ignored.
pub const BODY_UNAVAILABLE: &str = "spoke:body-unavailable";

/// Content kept per page. A few large attachments can reach it.
const PAGE_CONTENT: usize = 96 * 1024 * 1024;

/// Reports whether a message is a placeholder without its content.
pub fn body_unavailable(message: &Message) -> bool {
    message.labels.iter().any(|label| label == BODY_UNAVAILABLE)
}

/// What a page leaves out. `Page.next` tells whether more pages follow.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    /// Messages without their body and attachments.
    pub unavailable: usize,
    /// The provider reached its result limit, so older matches can be missing.
    pub limited: bool,
}

impl Coverage {
    /// Counts the placeholders in a page of any kind.
    pub fn of(page: &Page) -> Self {
        Self {
            unavailable: page.messages.iter().filter(|m| body_unavailable(m)).count(),
            limited: false,
        }
    }

    pub fn is_complete(self) -> bool {
        self.unavailable == 0 && !self.limited
    }
}

/// Drops all content, so that a partial body never passes for the whole message.
pub(crate) fn placeholder(mut message: Message) -> Message {
    message.body = String::new();
    message.body_runs = Vec::new();
    message.attachments = Vec::new();
    if !body_unavailable(&message) {
        message.labels.push(BODY_UNAVAILABLE.into());
    }
    message
}

/// Bounds the memory of a page. A message that does not fit loses its content
/// instead of failing the page, which would stop at the same place every time.
pub(crate) struct Budget(usize);

impl Default for Budget {
    fn default() -> Self {
        Self(PAGE_CONTENT)
    }
}

impl Budget {
    /// Adds a message to its page. A missing one is listed as removed. Any other
    /// failure can pass, so it fails the page.
    pub fn add(&mut self, page: &mut Page, id: &str, loaded: Result<Message>) -> Result<()> {
        match loaded {
            Ok(message) => page.messages.push(self.admit(message)),
            Err(Error::NotFound) => page.removed.push(id.into()),
            Err(e) => return Err(e),
        }
        Ok(())
    }

    pub(super) fn admit(&mut self, mut message: Message) -> Message {
        if message.body.len() > spoke_model::MAX_BODY_BYTES
            || message.attachments.len() > spoke_model::MAX_ATTACHMENT_COUNT
            || size(&message) > self.0
        {
            message = placeholder(message);
        }
        self.0 = self.0.saturating_sub(size(&message));
        message
    }
}

fn size(m: &Message) -> usize {
    let lists = [&m.to, &m.cc, &m.bcc, &m.references, &m.labels];
    let files = m.attachments.iter();
    m.body.len()
        + std::mem::size_of_val(m.body_runs.as_slice())
        + m.subject.len()
        + lists.into_iter().flatten().map(String::len).sum::<usize>()
        + files.map(|a| a.name.len() + a.data.len()).sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use spoke_model::Attachment;

    fn mail(id: &str, body: usize, file: usize) -> Message {
        Message {
            id: id.into(),
            subject: "Plan".into(),
            to: vec!["pat@example.test".into()],
            body: "b".repeat(body),
            attachments: vec![Attachment {
                name: "a.bin".into(),
                mime: "application/octet-stream".into(),
                data: "A".repeat(file),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn oversized_pages_keep_every_message_and_all_content_that_fits() {
        let mut budget = Budget(1000);
        let page = Page {
            messages: [
                mail("fits", 100, 400),
                mail("large", 10, 900),
                mail("after", 300, 0),
            ]
            .into_iter()
            .map(|m| budget.admit(m))
            .collect(),
            ..Default::default()
        };
        assert_eq!(page.messages[0], mail("fits", 100, 400));
        assert_eq!(page.messages[2], mail("after", 300, 0));
        let large = &page.messages[1];
        assert!(body_unavailable(large) && large.body.is_empty() && large.attachments.is_empty());
        assert_eq!(
            (large.subject.as_str(), large.to.len(), large.labels.len()),
            ("Plan", 1, 1)
        );
        let coverage = Coverage::of(&page);
        assert_eq!((coverage.unavailable, coverage.limited), (1, false));
        assert!(!coverage.is_complete());
    }

    #[test]
    fn a_message_beyond_the_cache_limits_cannot_block_the_next_one() {
        let mut budget = Budget::default();
        let mut too_many = mail("files", 4, 6);
        too_many.attachments.resize(
            spoke_model::MAX_ATTACHMENT_COUNT + 1,
            too_many.attachments[0].clone(),
        );
        let mut page = Page::default();
        for item in [
            too_many,
            mail("huge", spoke_model::MAX_BODY_BYTES + 1, 0),
            mail("small", 5, 1),
        ] {
            let id = item.id.clone();
            budget.add(&mut page, &id, Ok(item)).unwrap();
        }
        assert_eq!(Coverage::of(&page).unavailable, 2);
        assert!(
            page.messages[..2]
                .iter()
                .all(|m| m.body.is_empty() && m.attachments.is_empty() && m.subject == "Plan")
        );
        assert_eq!(page.messages[2], mail("small", 5, 1));
    }

    #[test]
    fn placeholders_release_their_content_and_carry_one_label() {
        let mut message = mail("m", 4096, 4096);
        let unstyled = size(&message);
        message.body_runs.push(spoke_model::BodyRun {
            start: 0,
            length: 5,
            style: 1,
        });
        assert_eq!(size(&message), unstyled + size_of::<spoke_model::BodyRun>());
        let admitted = Budget(unstyled).admit(message);
        assert!(body_unavailable(&admitted));
        assert_eq!(admitted.body_runs.capacity(), 0);
        let twice = placeholder(admitted);
        assert_eq!(twice.body_runs.capacity(), 0);
        assert_eq!(twice.labels, [BODY_UNAVAILABLE]);
        assert_eq!(
            (twice.body.capacity(), twice.attachments.capacity()),
            (0, 0)
        );
        assert!(Coverage::default().is_complete());
        assert_eq!(
            serde_json::to_string(&Coverage {
                unavailable: 1,
                limited: true
            })
            .unwrap(),
            r#"{"unavailable":1,"limited":true}"#
        );
    }
}
