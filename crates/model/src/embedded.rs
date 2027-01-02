use super::{BodyImage, ImageSource, MAX_ATTACHMENT_COUNT};
use std::{collections::BTreeMap, fmt, sync::Arc};

pub const MAX_EMBEDDED_IMAGE_BYTES: usize = 1024 * 1024;
const MAX_TOTAL: usize = 2 * MAX_EMBEDDED_IMAGE_BYTES;
// This range is part of the on-disk format, independent of the attachment limit.
pub const EMBEDDED_IMAGE_START: usize = 1 << 16;
const _: () = assert!(MAX_ATTACHMENT_COUNT <= EMBEDDED_IMAGE_START);
const PICTURES: std::ops::Range<usize> = EMBEDDED_IMAGE_START..EMBEDDED_IMAGE_START + 64;

impl ImageSource {
    /// Local pictures share the encrypted file store. Positions after the
    /// last possible MIME attachment belong to graphics from the HTML itself.
    /// Older readers can still decode the message and show the alt text.
    pub fn embedded_position(&self) -> Option<usize> {
        match self {
            Self::Attachment(position) if PICTURES.contains(position) => Some(*position),
            _ => None,
        }
    }
}

/// The parser hands these bytes directly to the store. They never belong
/// in message JSON, attachment lists, search results or text previews.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct EmbeddedImages(BTreeMap<usize, Arc<[u8]>>);

impl fmt::Debug for EmbeddedImages {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("EmbeddedImages")
            .field(&self.0.len())
            .finish()
    }
}

impl EmbeddedImages {
    pub fn insert(&mut self, data: Vec<u8>) -> Option<ImageSource> {
        if data.is_empty() || data.len() > MAX_EMBEDDED_IMAGE_BYTES {
            return None;
        }
        if let Some((&position, _)) = self.0.iter().find(|(_, bytes)| bytes.as_ref() == data) {
            return Some(ImageSource::Attachment(position));
        }
        if self.byte_len() + data.len() > MAX_TOTAL {
            return None;
        }
        let mut free = PICTURES;
        let position = free.find(|i| !self.0.contains_key(i))?;
        self.0.insert(position, data.into());
        Some(ImageSource::Attachment(position))
    }

    pub fn get(&self, source: &ImageSource) -> Option<&[u8]> {
        self.0.get(&source.embedded_position()?).map(AsRef::as_ref)
    }

    pub fn byte_len(&self) -> usize {
        self.0.values().map(|bytes| bytes.len()).sum()
    }

    pub fn retain_referenced(&mut self, images: &[BodyImage]) {
        self.0.retain(|i, _| {
            images
                .iter()
                .any(|image| image.source.embedded_position() == Some(*i))
        });
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, &[u8])> {
        self.0.iter().map(|(&index, bytes)| (index, bytes.as_ref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_graphics_share_space_without_taking_attachment_positions() {
        let mut graphics = EmbeddedImages::default();
        assert_eq!(graphics.insert(Vec::new()), None);
        assert_eq!(graphics.insert(vec![0; MAX_EMBEDDED_IMAGE_BYTES + 1]), None);
        let a = graphics.insert(vec![1; MAX_EMBEDDED_IMAGE_BYTES]).unwrap();
        let b = graphics.insert(vec![2; MAX_EMBEDDED_IMAGE_BYTES]).unwrap();
        assert_eq!(graphics.byte_len(), MAX_TOTAL);
        assert_eq!(
            graphics.insert(vec![1; MAX_EMBEDDED_IMAGE_BYTES]),
            Some(a.clone())
        );
        assert!(graphics.insert(vec![3]).is_none());
        assert!(
            graphics
                .get(&ImageSource::Attachment(MAX_ATTACHMENT_COUNT - 1))
                .is_none()
        );
        graphics.retain_referenced(&[BodyImage {
            offset: 0,
            alt: String::new(),
            source: b.clone(),
        }]);
        assert!(graphics.get(&a).is_none());
        let c = graphics.insert(vec![3]).unwrap();
        assert_ne!(b, c);
        assert_eq!(graphics.get(&b).unwrap()[0], 2);
        assert_eq!(graphics.byte_len(), MAX_EMBEDDED_IMAGE_BYTES + 1);
        assert_eq!(format!("{graphics:?}"), "EmbeddedImages(2)");
    }
}
