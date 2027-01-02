//! Mail whose content cannot be loaded, and what a result leaves out.
use crate::{Client, ContentRetry, Error, Result, Transport};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use spoke_model::{Message, Page};

/// One sample per listing, including when a saved walk spans app launches.
/// Sampling links 1, 3, 7, 15, ... eventually spans any cycle, without
/// keeping a growing history of provider URLs.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct PageCheckpoint {
    pages: u64,
    link: [u8; 16],
}

impl PageCheckpoint {
    /// Call when following a link, not when draining another batch of
    /// messages on the current page. A new walk begins with no current link.
    pub fn advance(
        previous: Option<Self>,
        current: Option<&str>,
        next: Option<&str>,
    ) -> Result<Option<Self>> {
        let Some(next) = next else { return Ok(None) };
        let mut link = [0; 16];
        link.copy_from_slice(&Sha256::digest(next.as_bytes())[..16]);
        let previous = previous.filter(|_| current.is_some());
        if current == Some(next) || previous.is_some_and(|p| p.link == link) {
            return Err(Error::Protocol);
        }
        let Some(mut sample) = previous else {
            return Ok(Some(Self { pages: 1, link }));
        };
        sample.pages = sample.pages.saturating_add(1);
        if sample.pages.saturating_add(1).is_power_of_two() {
            sample.link = link;
        }
        Ok(Some(sample))
    }
}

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
    /// Messages without their body and attachments, including deferred IDs.
    pub unavailable: usize,
    /// The provider reached its result limit, so older matches can be missing.
    pub limited: bool,
    /// A POP3 content transfer ended early after a valid listing. This is
    /// local retry information, independent of how many headers we saved.
    #[serde(skip)]
    pub interrupted: bool,
}

impl Coverage {
    /// Counts unavailable messages in a page of any kind.
    pub fn of(page: &Page) -> Self {
        Self {
            unavailable: page.messages.iter().filter(|m| body_unavailable(m)).count()
                + page.deferred.len(),
            limited: false,
            interrupted: false,
        }
    }

    pub fn is_complete(self) -> bool {
        self.unavailable == 0 && !self.limited
    }
}

/// Only item GETs can be deferred. Listing, folder and identity checks
/// must still succeed before committing the page.
pub(super) struct ImportRetry {
    deferred: Vec<String>,
    failure: Option<Error>,
    defer_page: bool,
    verify_access: bool,
}

impl ImportRetry {
    pub fn new(retry: ContentRetry) -> Self {
        Self {
            deferred: Vec::new(),
            failure: None,
            defer_page: retry == ContentRetry::DeferPage,
            verify_access: false,
        }
    }

    pub fn message(
        &mut self,
        id: &str,
        body: Result<Option<Vec<u8>>>,
        load: impl FnOnce(Result<Option<Vec<u8>>>) -> Result<Message>,
    ) -> Result<Option<Message>> {
        // A provider can refuse a body or time out while transferring it.
        // Only accept a verified fallback. An inaccessible mailbox or a
        // lost connection must not turn into a page of deferred IDs.
        let result = match body {
            Err(original @ (Error::Forbidden | Error::Offline)) => match load(body) {
                Err(Error::Server | Error::TooLarge | Error::Invalid) => Err(original),
                other => other,
            },
            other => load(other),
        };
        self.item(id, result)
    }

    pub fn item<T>(&mut self, id: &str, result: Result<T>) -> Result<Option<T>> {
        match result {
            Err(e)
                if crate::transport::valid_path_segment(id)
                    && (matches!(e, Error::Server | Error::TooLarge | Error::Invalid)
                        || self.defer_page && matches!(e, Error::Offline | Error::Forbidden)) =>
            {
                self.verify_access |= matches!(e, Error::Offline | Error::Forbidden);
                self.failure.get_or_insert(e);
                self.deferred.push(id.to_owned());
                Ok(None)
            }
            other => other.map(Some),
        }
    }

    pub fn finish(
        self,
        page: &mut Page,
        listed: usize,
        client: &Client<impl Transport>,
    ) -> Result<()> {
        // A verified unchanged sibling counts even when it required no
        // write. Give a widespread outage extra attempts before advancing.
        if self.deferred.len() > 1
            && self.deferred.len() == listed
            && !self.defer_page
            && let Some(error) = self.failure
        {
            return Err(error);
        }
        // On a singleton or an entire page of refusals we have no successful
        // sibling to distinguish an item failure from a lost connection.
        // Recheck the authenticated mailbox before checkpointing those IDs.
        if self.verify_access && self.deferred.len() == listed {
            let account = &client.account;
            let (profile, _) = crate::profile_with(
                &client.transport,
                account.provider,
                false,
                Some(&account.email),
            )?;
            if !profile.email.eq_ignore_ascii_case(&account.email) {
                return Err(Error::AccountMismatch);
            }
        }
        page.deferred = self.deferred;
        Ok(())
    }
}

/// Drops all content, so that a partial body never passes for the whole message.
pub(crate) fn placeholder(mut message: Message) -> Message {
    message.body = String::new();
    message.body_runs = Vec::new();
    message.body_images = Vec::new();
    message.embedded_images = Default::default();
    message.reader_html = None;
    message.html_targets.clear();
    message.html_version = None;
    message.html_deferred = false;
    message.images_scanned = false;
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
    /// A deferred read has no message yet. Only a confirmed deletion
    /// removes an ID from the mailbox.
    pub fn add(
        &mut self,
        page: &mut Page,
        id: &str,
        loaded: Result<impl Into<Option<Message>>>,
    ) -> Result<()> {
        match loaded.map(Into::into) {
            Ok(Some(message)) => page.messages.push(self.admit(message)),
            Ok(None) => {}
            Err(Error::NotFound) => page.removed.push(id.into()),
            Err(e) => return Err(e),
        }
        Ok(())
    }

    pub(super) fn admit(&mut self, mut message: Message) -> Message {
        // Optional formatting must never displace a readable body or its files.
        if (message.reader_html.is_some() || message.embedded_images.byte_len() > 0)
            && size(&message) > self.0
        {
            message.reader_html = None;
            message.html_targets.clear();
            message.html_deferred = true;
            if size(&message) > self.0 {
                message.embedded_images = Default::default();
                // Removing picture slots invalidates the original HTML indices.
                message
                    .body_images
                    .retain(|image| image.source.embedded_position().is_none());
            }
        }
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
    let lists = [
        &m.to,
        &m.cc,
        &m.bcc,
        &m.references,
        &m.labels,
        &m.html_targets,
    ];
    let files = m.attachments.iter();
    m.body.len()
        + m.embedded_images.byte_len()
        + m.reader_html.as_ref().map_or(0, String::len)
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
    fn embedded_bytes_count_once_and_never_displace_text_or_real_attachments() {
        use spoke_model::{BodyImage, ImageSource};
        let mut receipt = mail("receipt", 100, 20);
        receipt.reader_html = Some(r#"<img src="spoke-image://local/0">"#.into());
        let picture = receipt.embedded_images.insert(vec![1; 300]).unwrap();
        receipt.body_images = [picture.clone(), picture, ImageSource::Attachment(0)]
            .into_iter()
            .map(|source| BodyImage {
                offset: 0,
                alt: String::new(),
                source,
            })
            .collect();
        let total = size(&receipt);
        let full = Budget(total).admit(receipt.clone());
        assert_eq!(full, receipt);
        let partial = Budget(total - 1).admit(receipt.clone());
        assert!(partial.reader_html.is_none() && partial.html_deferred);
        assert_eq!(partial.embedded_images.byte_len(), 300);
        let saved = Budget(225).admit(receipt.clone());
        assert_eq!(saved.body, receipt.body);
        assert_eq!(saved.attachments, receipt.attachments);
        assert!(saved.reader_html.is_none() && saved.needs_html_refresh());
        assert_eq!(saved.embedded_images.byte_len(), 0);
        assert_eq!(saved.body_images, receipt.body_images[2..]);
        let header = Budget(1).admit(receipt);
        assert!(body_unavailable(&header));
        assert_eq!(header.embedded_images.byte_len(), 0);
        assert!(header.body_images.is_empty());
    }

    #[test]
    fn an_omitted_fragment_can_still_be_refreshed_on_open() {
        let mut receipt = mail("receipt", 100, 20);
        receipt.html_version = Some(spoke_model::READER_HTML_VERSION);
        receipt.reader_html = Some("<p>Receipt</p>".into());
        receipt.html_targets = vec![format!("https://shop.example/{}", "a".repeat(240))];
        let saved = Budget(225).admit(receipt);
        assert!(saved.needs_html_refresh());
        assert!(saved.reader_html.is_none() && saved.html_targets.is_empty());
        assert_eq!(saved.body.len(), 100);
        assert_eq!(saved.attachments.len(), 1);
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
                limited: true,
                interrupted: true,
            })
            .unwrap(),
            r#"{"unavailable":1,"limited":true}"#
        );
    }
}
