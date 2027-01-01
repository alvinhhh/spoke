use super::*;
use spoke_model::ImageSource;
use std::collections::BTreeSet;
use url::Url;

struct VerifiedPictures {
    mail: Message,
    files: Vec<Option<AttachmentInfo>>,
    layout: PictureLayout,
}

/// Used only by the policy engine. The reader never receives the image URLs.
pub struct PictureContext {
    pub sender: Option<String>,
    pub once_only: bool,
    pub origins: BTreeSet<String>,
}

fn once_only(mail: &Message) -> bool {
    ["spam", "junk", "trash", "junkemail", "deleteditems"]
        .iter()
        .any(|name| mail.folder.eq_ignore_ascii_case(name))
}

impl VerifiedPictures {
    fn context(&self) -> PictureContext {
        // A From address alone is not proof of origin. An address exception
        // must not authorize a new site introduced by another message.
        let origins = self
            .mail
            .body_images
            .iter()
            .filter_map(|image| {
                let ImageSource::Remote(raw) = &image.source else {
                    return None;
                };
                let url = Url::parse(raw).ok()?;
                (url.scheme() == "https" && url.has_host())
                    .then(|| url.origin().ascii_serialization())
            })
            .collect();
        PictureContext {
            sender: self.layout.sender.clone(),
            once_only: once_only(&self.mail),
            origins,
        }
    }
}

#[derive(Serialize)]
pub struct PictureLayout {
    pub version: String,
    pub sender: Option<String>,
    items: Vec<Picture>,
}

#[derive(Serialize)]
struct Picture {
    offset: u32,
    alt: String,
    remote: bool,
}

pub enum PictureSource {
    Embedded(Vec<u8>),
    Remote(String),
}

impl Mailbox {
    pub(super) fn picture_layout(
        &self,
        mail: &Message,
        files: &[Option<AttachmentInfo>],
    ) -> Result<Option<PictureLayout>> {
        if mail.body_images.is_empty()
            || mail.folder == "drafts"
            || mail.labels.iter().any(|s| s == "spoke:body-unavailable")
        {
            return Ok(None);
        }
        // Bind a reader selection to this installation of the mailbox. A
        // reused UID, new attachment bytes or changed image URL invalidates it.
        let mut hash = Sha256::new();
        hash.update(json(&(
            &self.generation,
            &self.account.id,
            &mail.id,
            &mail.internet_id,
            &mail.thread_id,
            &mail.from,
            once_only(mail),
            &mail.body_images,
            files,
        ))?);
        if let Some(html) = &mail.reader_html {
            hash.update(json(html)?);
            hash.update(json(&mail.html_targets)?);
        }
        hash.update(mail.body.as_bytes());
        Ok(Some(PictureLayout {
            version: hex(&hash.finalize()),
            sender: crate::rules::address(&mail.from).ok(),
            items: mail
                .body_images
                .iter()
                .map(|image| Picture {
                    offset: image.offset,
                    alt: image.alt.clone(),
                    remote: matches!(image.source, ImageSource::Remote(_)),
                })
                .collect(),
        }))
    }

    fn verified_pictures(&self, id: &str, version: &str) -> Result<VerifiedPictures> {
        let mail = self.message(id)?;
        if mail.id != id || mail.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        let files = self.file_info(&mail)?;
        let layout = self
            .picture_layout(&mail, &files)?
            .filter(|layout| layout.version == version)
            .ok_or(Error::Conflict)?;
        Ok(VerifiedPictures {
            mail,
            files,
            layout,
        })
    }

    pub fn picture_context(&self, id: &str, version: &str) -> Result<PictureContext> {
        Ok(self.verified_pictures(id, version)?.context())
    }

    /// Never accept a URL or arbitrary attachment reference from a client.
    pub fn reader_picture(
        &self,
        id: &str,
        version: &str,
        index: usize,
    ) -> Result<(PictureContext, PictureSource)> {
        let verified = self.verified_pictures(id, version)?;
        let image = verified.mail.body_images.get(index).ok_or(Error::Invalid)?;
        let source = match &image.source {
            ImageSource::Remote(url) => PictureSource::Remote(url.clone()),
            ImageSource::Attachment(i) => {
                let file = verified
                    .files
                    .get(*i)
                    .and_then(Option::as_ref)
                    .ok_or(Error::Unavailable)?;
                let (_, bytes) = self.file_bytes(id, *i, Some(&file.version), 4 * 1024 * 1024)?;
                PictureSource::Embedded(bytes)
            }
        };
        Ok((verified.context(), source))
    }
}
