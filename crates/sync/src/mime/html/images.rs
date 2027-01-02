use super::{MAX_LINK, Tag, reorders};
use crate::mime::{MAX_ID, prefix_bytes};
use crate::reader_image;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use percent_encoding::percent_decode_str;
use spoke_model::{EmbeddedImages, ImageSource, MAX_EMBEDDED_IMAGE_BYTES};
use std::collections::HashMap;
use url::Url;

const MAX_URL: usize = 2048;
const MAX_ALT: usize = 512;
const MAX_CANDIDATES: usize = 16;

#[derive(Default)]
pub(in crate::mime) struct Images {
    pub remote: u32,
    pub suspected: u32,
    pub scope: Vec<usize>,
    pub embedded: EmbeddedImages,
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
            if data_uri(src) {
                return;
            }
            // A query string can be as large as the entire body.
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
            for (src, _) in candidates(&set) {
                inspect(src.trim_end_matches(','));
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

    pub(super) fn source(&mut self, tag: &Tag, style: &str, omitted: bool) -> Option<ImageSource> {
        let variant = |original: Option<&Url>| {
            let set = tag.get("srcset")?;
            let width = super::fragment::image_dimension(tag, style, "width");
            responsive(&set, width, original)
        };
        let Some(src) = tag.get("src") else {
            return Some(ImageSource::Remote(variant(None)?.into()));
        };
        let src = src.trim_ascii();
        // A malformed inline image must never fall back to a remote srcset.
        if data_uri(src) {
            if omitted {
                return None;
            }
            return self.embedded.insert(decode_data_uri(src)?);
        }
        if !bounded(src) {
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
        let original = remote(src)?;
        let url = variant(Some(&original)).unwrap_or(original);
        Some(ImageSource::Remote(url.into()))
    }
}

fn data_uri(src: &str) -> bool {
    src.get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("data:"))
}

// Count encoded picture data separately from the rest of the letter, even
// for formats the reader can't display. Only decode the supported types.
pub(super) fn encoded_image(src: &str) -> Option<(&str, &str)> {
    let (header, payload) = src.split_once(',')?;
    if header.len() > MAX_URL {
        return None;
    }
    let mut parts = header.split(';').map(str::trim_ascii);
    let (media, subtype) = parts.next()?.split_once('/')?;
    if !media.eq_ignore_ascii_case("data:image")
        || subtype.is_empty()
        || !subtype
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'))
        || !parts.next_back()?.eq_ignore_ascii_case("base64")
    {
        return None;
    }
    let (mut charset, mut named) = (false, false);
    for part in parts {
        let (name, value) = part.split_once('=')?;
        if !charset && name.eq_ignore_ascii_case("charset") && value.eq_ignore_ascii_case("utf-8") {
            charset = true;
        } else if !named && name.eq_ignore_ascii_case("name") && !value.is_empty() {
            named = true;
        } else {
            return None;
        }
    }
    Some((subtype, payload))
}

fn decode_data_uri(src: &str) -> Option<Vec<u8>> {
    let (subtype, payload) = encoded_image(src)?;
    let kind = if subtype.eq_ignore_ascii_case("png") {
        "image/png"
    } else if subtype.eq_ignore_ascii_case("jpeg") || subtype.eq_ignore_ascii_case("jpg") {
        "image/jpeg"
    } else if subtype.eq_ignore_ascii_case("gif") {
        "image/gif"
    } else if subtype.eq_ignore_ascii_case("webp") {
        "image/webp"
    } else {
        return None;
    };
    // Allow MIME line wrapping, but bound both the copy and decoded allocation.
    const MAX_ENCODED: usize = MAX_EMBEDDED_IMAGE_BYTES.div_ceil(3) * 4;
    let compact;
    let encoded = if payload.bytes().any(|b| b.is_ascii_whitespace()) {
        compact = payload
            .bytes()
            .filter(|b| !b.is_ascii_whitespace())
            .take(MAX_ENCODED + 1)
            .collect::<Vec<_>>();
        compact.as_slice()
    } else {
        payload.as_bytes()
    };
    if encoded.len() > MAX_ENCODED {
        return None;
    }
    // If any padding is supplied it must be complete and canonical.
    let engine = if encoded.ends_with(b"=") {
        STANDARD
    } else {
        STANDARD_NO_PAD
    };
    let bytes = engine.decode(encoded).ok()?;
    (bytes.len() <= MAX_EMBEDDED_IMAGE_BYTES && reader_image::embedded_raster(kind, &bytes))
        .then_some(bytes)
}

fn bounded(src: &str) -> bool {
    src.len() <= MAX_URL
        && !src.contains(|c: char| c.is_whitespace() || c.is_control() || reorders(c))
}

// Commas inside a URL (especially data:) do not start new candidates.
// Preserve empty entries so placement can reject them without stopping inspection.
fn candidates(set: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = Some(set);
    std::iter::from_fn(move || {
        let input = rest.take()?.trim_ascii_start();
        if input.starts_with(',') {
            rest = Some(input.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ','));
            return Some(("", ""));
        }
        let token = input.split_ascii_whitespace().next().unwrap_or("");
        let src = token.strip_suffix(',').unwrap_or(token);
        let tail = &input[src.len()..];
        let descriptor = if let Some((descriptor, next)) = tail.split_once(',') {
            rest = Some(next);
            descriptor
        } else {
            tail
        };
        Some((src, descriptor.trim_ascii()))
    })
}

// Pick the smallest image that fills the declared width, or the largest
// available if none do. With no layout yet, aim for a narrow reading column.
fn responsive(set: &str, display_width: Option<u16>, original: Option<&Url>) -> Option<Url> {
    if set.len() > MAX_LINK {
        return None;
    }
    let mut widths = None;
    let mut sizes = Vec::new();
    let mut original_size = None;
    let mut best: Option<(f64, Url)> = None;
    for (src, descriptor) in candidates(set) {
        // CDN sizing options can contain commas, but two URLs without
        // a clear separator must never be interpreted as one request.
        if sizes.len() == MAX_CANDIDATES
            || !bounded(src)
            || src.split(',').skip(1).any(|part| {
                part.is_empty()
                    || part.starts_with("//")
                    || part
                        .split_once("://")
                        .is_some_and(|(prefix, _)| !prefix.contains('/'))
            })
        {
            return None;
        }
        let url = remote(src)?;
        let width = descriptor.ends_with('w');
        if *widths.get_or_insert(width) != width {
            return None;
        }
        let size = if let Some(w) = descriptor.strip_suffix('w') {
            if !w.bytes().all(|b| b.is_ascii_digit()) || super::tiny(w) {
                return None;
            }
            f64::from(w.parse::<u32>().ok()?)
        } else if descriptor.is_empty() {
            1.0
        } else {
            let x = descriptor.strip_suffix('x')?;
            if x.ends_with('.') || !x.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                return None;
            }
            x.parse::<f64>().ok()?
        };
        if !size.is_finite() || size <= 0.0 || sizes.contains(&size) {
            return None;
        }
        sizes.push(size);
        if original == Some(&url) {
            original_size = Some(size);
        }
        let target = if width {
            f64::from(display_width.unwrap_or(480))
        } else {
            1.0
        };
        if best.as_ref().is_none_or(|&(chosen, _)| {
            if chosen < target {
                size > chosen
            } else {
                size >= target && size < chosen
            }
        }) {
            best = Some((size, url));
        }
    }
    let (size, url) = best?;
    // Only upgrade a thumbnail the sender explicitly lists among the
    // variants. A higher resolution must not change who gets the request.
    if let Some(original) = original
        && (size <= original_size? || url.origin() != original.origin())
    {
        return None;
    }
    Some(url)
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
fn remote(src: &str) -> Option<Url> {
    let rest = src.strip_prefix("//").or_else(|| {
        let (scheme, rest) = src.split_once("://")?;
        scheme.eq_ignore_ascii_case("https").then_some(rest)
    })?;
    let url = reader_image::target(&format!("https://{rest}")).ok()?;
    (url.as_str().len() <= MAX_URL).then_some(url)
}
