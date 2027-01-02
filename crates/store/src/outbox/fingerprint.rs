//! Recognises our own draft after a provider had it. Providers drop names, sort and merge
//! recipients, and rewrite line endings, file types and encodings.
use super::address;
use crate::json;
use base64::{
    Engine, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};
use sha2::{Digest, Sha256};
use spoke_model::Draft;

/// Padding is optional in practice. Any other deviation means damaged data.
const WIRE: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// Stands for the content of a draft. It is stored, so other rules need another version number.
pub(super) fn of(d: &Draft) -> String {
    normal(d).unwrap_or_else(|| exact(d))
}
/// Whether one of these stands for what `copy` holds.
pub(super) fn known(prints: &[String], copy: &Draft) -> bool {
    normal(copy).is_some_and(|p| prints.contains(&p)) || prints.contains(&exact(copy))
}

/// Version 2. Equal exactly if `spoke_sync::same_draft` holds: the recipients would get the same.
/// `None` if a part cannot be read with certainty. Then only the same bytes are the same draft.
/// A Sent item may omit Bcc. Equality on public recipients alone is a
/// reason to ask, never proof that the full envelope was delivered.
pub(super) fn without_bcc(d: &Draft) -> Option<String> {
    normalized(d, "")
}

fn normal(d: &Draft) -> Option<String> {
    normalized(d, &d.bcc)
}

fn normalized(d: &Draft, bcc: &str) -> Option<String> {
    let mut recipients = Vec::new();
    for field in [d.to.as_str(), d.cc.as_str(), bcc] {
        let mut people = address::strict(field)?;
        people.sort_unstable();
        people.dedup();
        recipients.push(people);
    }
    let text = d.plain_body()?.replace("\r\n", "\n").replace('\r', "\n");
    let text = text.replace('\0', "");
    let lines = text.trim_end().lines().map(str::trim_end);
    let mut files = Vec::new();
    for file in &d.attachments {
        let bytes = WIRE.decode(&file.data).ok()?;
        files.push((&file.name, format!("{:x}", Sha256::digest(bytes))));
    }
    files.sort_unstable();
    let content = (
        recipients,
        d.subject.trim(),
        lines.collect::<Vec<_>>(),
        files,
    );
    Some(format!("2:{:x}", Sha256::digest(json(&content).ok()?)))
}

/// Version 1, without a prefix. Byte for byte, except that a CRLF in the body is a newline.
fn exact(d: &Draft) -> String {
    let mut hasher = Sha256::new();
    // Lengths keep text from moving between neighbouring fields unnoticed.
    let mut add = |part: &str| {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part);
    };
    for part in [&d.to, &d.cc, &d.bcc, &d.subject] {
        add(part);
    }
    add(&d
        .plain_body()
        .unwrap_or_else(|| (&d.body).into())
        .replace("\r\n", "\n"));
    for file in &d.attachments {
        for part in [&file.name, &file.mime, &file.data] {
            add(part);
        }
    }
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use spoke_model::Attachment;

    fn file(name: &str, mime: &str, data: &str) -> Attachment {
        Attachment {
            name: name.into(),
            mime: mime.into(),
            data: data.into(),
        }
    }
    fn local() -> Draft {
        Draft {
            id: "d".into(),
            account_id: "work".into(),
            to: "\"Chen, Maya\" <Maya@paper.example>, Lee <lee@paper.example>".into(),
            cc: "studio@northwind.example".into(),
            subject: " Re: Quote ".into(),
            body: "Two  words \n\n  indented\t\nend\n\n".into(),
            attachments: vec![
                file("note.txt", "text/plain", "YWJj"),
                file("a.bin", "", "AAE="),
            ],
            revision: 3,
            ..Draft::default()
        }
    }
    /// The same draft as a provider returns it.
    fn returned() -> Draft {
        Draft {
            to: "lee@paper.example, maya@paper.example".into(),
            subject: "Re: Quote".into(),
            body: "Two  words\r\n\r\n  indented\r\nend".into(),
            attachments: vec![
                file("a.bin", "application/octet-stream", "AAE"),
                file("note.txt", "text/plain; charset=utf-8", "YWJj"),
            ],
            thread_id: Some("assigned".into()),
            ..Draft {
                cc: "Studio@northwind.example; studio@northwind.example".into(),
                ..Draft::default()
            }
        }
    }

    #[test]
    fn a_round_trip_changes_nothing() {
        assert_eq!(of(&local()), of(&returned()));
        assert!(known(&["old".into(), of(&local())], &returned()));
    }

    #[test]
    fn whatever_a_recipient_would_notice_does() {
        type Change = fn(&mut Draft);
        let changes: [(&str, Change); 17] = [
            ("another recipient", |d| d.to.push_str(", x@paper.example")),
            ("one recipient less", |d| d.to = "maya@paper.example".into()),
            ("another address", |d| {
                d.to = "maya@paper.example.org, lee@paper.example".into()
            }),
            ("copied instead", |d| {
                d.to = "maya@paper.example".into();
                d.cc.push_str(", lee@paper.example");
            }),
            ("copied in secret", |d| {
                std::mem::swap(&mut d.cc, &mut d.bcc)
            }),
            ("subject", |d| d.subject = "Re:  Quote".into()),
            ("case", |d| d.subject = "re: quote".into()),
            ("space inside a line", |d| {
                d.body = d.body.replace("Two  words", "Two words")
            }),
            ("indentation", |d| {
                d.body = d.body.replace("  indented", "indented")
            }),
            ("empty line", |d| {
                d.body = d.body.replace("\r\n\r\n", "\r\n")
            }),
            ("another line", |d| d.body.push_str("\r\nPS")),
            ("text moved to the subject", |d| {
                d.subject.push_str(" Two");
                d.body = d.body.replace("Two  words", " words");
            }),
            ("other bytes under the same name", |d| {
                d.attachments[1].data = "YWJk".into()
            }),
            ("another name for the same bytes", |d| {
                d.attachments[1].name = "note2.txt".into()
            }),
            ("names swapped", |d| {
                d.attachments[0].name = "note.txt".into();
                d.attachments[1].name = "a.bin".into();
            }),
            ("a file less", |d| d.attachments.truncate(1)),
            ("a file twice", |d| {
                let twice = d.attachments[1].clone();
                d.attachments.push(twice);
            }),
        ];
        for (what, change) in changes {
            let mut other = returned();
            change(&mut other);
            assert!(!known(&[of(&local())], &other), "{what} went unnoticed");
        }
    }

    #[test]
    fn unreadable_parts_are_compared_byte_for_byte() {
        let changes: [fn(&mut Draft); 7] = [
            |d| d.to = "Maya".into(),
            |d| d.to.push(','),
            |d| d.cc = "Team: a@paper.example;".into(),
            |d| d.bcc = "\"Maya <maya@paper.example>".into(),
            |d| d.cc = "maya@paper.example lee@paper.example".into(),
            |d| d.attachments[0].data = "YW-j".into(),
            |d| d.attachments[0].data = "YWJj\n".into(),
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut d = local();
            change(&mut d);
            let print = [of(&d)];
            assert!(!print[0].starts_with("2:"), "{i}");
            assert!(known(&print, &d), "{i}");
            assert!(!known(&print, &local()), "{i}");
            let mut other = d.clone();
            other.body.push(' ');
            assert!(!known(&print, &other), "{i}");
        }
    }

    /// Mailboxes hold these. If this fails, add a version instead of changing one.
    #[test]
    fn stored_versions_keep_their_meaning() {
        let one = "e81ee7d6995375662eecf255e98f59f384cae615b6638cd571d7c5736072ce21".to_owned();
        let two = "2:9bcfebf41736d061d332ef97830144b4b24e9ffded2cffda89e6b808bf880181".to_owned();
        assert_eq!((exact(&local()), of(&local())), (one.clone(), two));
        // Version 1 means exactly these bytes.
        assert!(known(std::slice::from_ref(&one), &local()));
        assert!(!known(&[one], &returned()));
    }
}
