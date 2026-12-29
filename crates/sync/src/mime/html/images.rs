use super::{MAX_LINK, Tag, reorders};
use crate::mime::{MAX_ID, prefix_bytes};
use crate::reader_image;
use percent_encoding::percent_decode_str;
use spoke_model::ImageSource;
use std::collections::HashMap;
use url::Url;

const MAX_URL: usize = 2048;
const MAX_ALT: usize = 512;

#[derive(Default)]
pub(in crate::mime) struct Images {
    pub remote: u32,
    pub suspected: u32,
    pub scope: Vec<usize>,
    inline: HashMap<String, Option<(usize, Vec<usize>)>>,
}

impl Images {
    /// Count elements, not alternative resolutions of the same image. The
    /// tally includes hidden images and versions that are not displayed.
    /// Returns whether the source looks like a tracker.
    pub(super) fn inspect(&mut self, tag: &Tag, concealed: bool) -> bool {
        let mut remote = false;
        let mut suspicious = false;
        let mut inspect = |src: &str| {
            let src = src.trim_ascii();
            // A data URI or query string can be as large as the entire body.
            // Only inspect a bounded prefix for a remote origin and pixel hints.
            let src = prefix_bytes(src, MAX_LINK);
            let absolute;
            let src = if src.starts_with("//") {
                absolute = format!("https:{src}");
                &absolute
            } else {
                src
            };
            let Ok(url) = Url::parse(src) else { return };
            if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
                return;
            }
            remote = true;
            suspicious |= reader_image::suspected_tracker(&url);
        };
        if tag.name != "source"
            && let Some(src) = tag.get("src")
        {
            inspect(&src);
        }
        if tag.name != "input"
            && let Some(set) = tag.get("srcset")
        {
            // A URL can include commas (in particular data: images). Skip
            // descriptors up to the next separator after each URL.
            let mut rest = set.as_ref();
            while !rest.is_empty() {
                rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
                let end = rest
                    .find(|c: char| c.is_ascii_whitespace())
                    .unwrap_or(rest.len());
                let (src, tail) = rest.split_at(end);
                inspect(src.trim_end_matches(','));
                rest = if src.ends_with(',') {
                    tail
                } else {
                    tail.split_once(',').map_or("", |(_, tail)| tail)
                };
            }
        }
        if remote {
            self.remote += 1;
            if concealed || suspicious {
                self.suspected += 1;
            }
        }
        suspicious
    }

    /// Count every claimant, even if only one of them is an inline raster.
    pub fn register(&mut self, id: &str, index: Option<usize>, scope: &[usize]) {
        self.inline
            .entry(id.to_owned())
            .and_modify(|slot| *slot = None)
            .or_insert_with(|| index.map(|index| (index, scope.to_vec())));
    }

    pub(super) fn source(&self, tag: &Tag) -> Option<ImageSource> {
        let src = tag.get("src")?;
        let src = src.trim_ascii();
        if src.len() > MAX_URL
            || src.contains(|c: char| c.is_whitespace() || c.is_control() || reorders(c))
        {
            return None;
        }
        if src
            .get(..4)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("cid:"))
        {
            let id = percent_decode_str(&src[4..]).decode_utf8().ok()?;
            if id.is_empty()
                || id.len() > MAX_ID
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && !matches!(b, b'<' | b'>'))
            {
                return None;
            }
            let (index, scope) = self.inline.get(id.as_ref())?.as_ref()?;
            return self
                .scope
                .starts_with(scope)
                .then_some(ImageSource::Attachment(*index));
        }
        remote(src).map(ImageSource::Remote)
    }
}

pub(super) fn alt(tag: &Tag) -> String {
    let label = tag.label().unwrap_or_default();
    let clean: String = prefix_bytes(&label, MAX_ALT)
        .chars()
        .filter(|&c| !reorders(c) && !c.is_control())
        .collect();
    clean.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Do not resolve names here. The loader must still validate the resolved
/// address and the actual image data at the time of an authorized request.
fn remote(src: &str) -> Option<String> {
    let rest = src.strip_prefix("//").or_else(|| {
        let (scheme, rest) = src.split_once("://")?;
        scheme.eq_ignore_ascii_case("https").then_some(rest)
    })?;
    let url = reader_image::target(&format!("https://{rest}")).ok()?;
    (url.as_str().len() <= MAX_URL).then(|| url.into())
}
