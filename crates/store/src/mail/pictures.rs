use super::*;
use spoke_model::ImageSource;
use std::collections::{BTreeSet, HashMap};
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
    #[serde(rename = "sameAs", skip_serializing_if = "Option::is_none")]
    same_as: Option<usize>,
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
        if mail
            .body_images
            .iter()
            .any(|p| p.source.embedded_position().is_some())
        {
            let mut statement = self.db.prepare_cached(
                "SELECT position,version FROM file_versions WHERE uid=?1 AND position>=?2 ORDER BY position",
            )?;
            let mut rows =
                statement.query(params![mail.id, spoke_model::EMBEDDED_IMAGE_START as i64])?;
            while let Some(row) = rows.next()? {
                hash.update(row.get::<_, i64>(0)?.to_le_bytes());
                hash.update(row.get::<_, Vec<u8>>(1)?);
            }
        }
        if let Some(html) = &mail.reader_html {
            hash.update(json(html)?);
            hash.update(json(&mail.html_targets)?);
        }
        hash.update(mail.body.as_bytes());
        let mut first_remote = HashMap::new();
        Ok(Some(PictureLayout {
            version: hex(&hash.finalize()),
            sender: crate::rules::address(&mail.from).ok(),
            items: mail
                .body_images
                .iter()
                .enumerate()
                .map(|(index, image)| Picture {
                    offset: image.offset,
                    alt: image.alt.clone(),
                    remote: matches!(image.source, ImageSource::Remote(_)),
                    same_as: match &image.source {
                        ImageSource::Remote(url) => {
                            let first = *first_remote.entry(url).or_insert(index);
                            (first != index).then_some(first)
                        }
                        _ => None,
                    },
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
            ImageSource::Attachment(i) if image.source.embedded_position().is_some() => {
                let (bytes, version): (Vec<u8>, Vec<u8>) = self.db.query_row(
                    "SELECT f.data,v.version FROM files f JOIN file_versions v USING(uid,position)
                     WHERE f.uid=?1 AND f.position=?2 AND length(f.data) BETWEEN 1 AND ?3",
                    params![id, *i as i64, spoke_model::MAX_EMBEDDED_IMAGE_BYTES as i64],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                ).optional()?.ok_or(Error::Unavailable)?;
                if version != Sha256::digest(&bytes)[..] {
                    return Err(Error::Conflict);
                }
                PictureSource::Embedded(bytes)
            }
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
