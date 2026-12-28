//! Folder names and what the folders are for.
use super::wire::Value;
use base64::{
    Engine, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};

pub(super) const INBOX: &str = "INBOX";
/// Flags of folders that only show mail kept elsewhere. Reading them too would
/// return every message twice.
const VIEWS: [&str; 3] = ["\\All", "\\Flagged", "\\Important"];

/// The role in `Message.folder`, its flag, and usual names for servers without flags.
/// The order is the order of synchronization, with other folders before the last two.
const ROLES: [(&str, &str, &[&str]); 6] = [
    ("inbox", "", &[]),
    (
        "sent",
        "\\Sent",
        &["Sent", "Sent Items", "Sent Messages", "Sent Mail"],
    ),
    ("archive", "\\Archive", &["Archive", "Archives"]),
    ("drafts", "\\Drafts", &["Drafts", "Draft"]),
    (
        "spam",
        "\\Junk",
        &["Junk", "Spam", "Junk E-mail", "Junk Email", "Bulk Mail"],
    ),
    (
        "trash",
        "\\Trash",
        &["Trash", "Deleted Items", "Deleted Messages", "Bin"],
    ),
];
const OTHERS: usize = 4;
/// Longer names are left out. They would end up in every message ID.
const MAX_NAME: usize = 1000;

/// A folder that the server listed.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Listed {
    pub name: String,
    /// The name for people.
    pub title: String,
    flags: Vec<String>,
    delimiter: Option<char>,
}

/// A folder to synchronize.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Mailbox {
    /// The name on the server.
    pub name: String,
    /// The value of `Message.folder`: a role, or the title of any other folder.
    pub folder: String,
    pub role: bool,
}

/// `INBOX` can be written in any case, but it is always the same folder.
pub(super) fn canonical(name: &str) -> String {
    if name.eq_ignore_ascii_case(INBOX) {
        INBOX.into()
    } else {
        name.into()
    }
}

/// Reads a LIST response after its first word. A name that cannot be repeated in a
/// command is left out.
pub(super) fn listed(values: &[Value], unicode: bool) -> Option<Listed> {
    let [Value::List(flags), delimiter, name, ..] = values else {
        return None;
    };
    let delimiter = match delimiter {
        Value::Text(d) => {
            let mut chars = std::str::from_utf8(d).ok()?.chars();
            let ch = chars.next()?;
            if chars.next().is_some() || ch.is_control() {
                return None;
            }
            Some(ch)
        }
        nil if nil.is("NIL") => None,
        _ => return None,
    };
    let name = canonical(name.text()?);
    if name.is_empty() || name.len() > MAX_NAME || name.contains(['\r', '\n', '\0']) {
        return None;
    }
    let title = if unicode { None } else { decode(&name) };
    Some(Listed {
        title: title.unwrap_or_else(|| name.clone()),
        flags: flags
            .iter()
            .map(|f| f.text().map(str::to_owned))
            .collect::<Option<_>>()?,
        delimiter,
        name,
    })
}

impl Listed {
    fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f.eq_ignore_ascii_case(flag))
    }

    // A mailbox called Archive can actually be a second Trash folder.
    // Never infer a disposition from its name over a conflicting server flag.
    fn has_other_role(&self, role: &str) -> bool {
        ROLES
            .iter()
            .skip(1)
            .any(|(_, flag, _)| *flag != role && self.has(flag))
    }

    /// The name of a folder at the top or directly below the inbox. Folders deeper
    /// down, or shared by others, do not get a role for their name alone.
    fn top(&self) -> Option<&str> {
        let Some(delimiter) = self.delimiter else {
            return Some(&self.title);
        };
        let mut parts = self.title.split(delimiter);
        match (parts.next()?, parts.next(), parts.next()) {
            (name, None, _) => Some(name),
            (inbox, Some(name), None) if inbox.eq_ignore_ascii_case(INBOX) => Some(name),
            _ => None,
        }
    }
}

/// A missing role is not enough. A hidden or unselectable archive still
/// owns its name, and an All Mail view may implement archiving with labels.
pub(super) fn can_add_archive(list: &[Listed]) -> bool {
    let mut inbox = false;
    for item in list {
        if item.has("\\Archive") || item.has("\\All") {
            return false;
        }
        if item.name == INBOX {
            if inbox || item.has("\\Noselect") || item.has("\\NonExistent") {
                return false;
            }
            inbox = true;
            continue;
        }
        let top = item
            .delimiter
            .and_then(|d| item.title.split_once(d))
            .map_or(item.title.as_str(), |(parent, _)| parent);
        // Do not guess a namespace on servers that keep folders under INBOX.
        if [INBOX, "Archive", "Archives"]
            .iter()
            .any(|name| top.eq_ignore_ascii_case(name))
        {
            return false;
        }
    }
    inbox
}

/// Gives each folder its role and puts the most useful ones first. The inbox is
/// always there, because some servers do not list it.
pub(super) fn arrange(listed: Vec<Listed>) -> Vec<Mailbox> {
    let mut left: Vec<Listed> = Vec::new();
    for item in listed {
        let opens = !item.has("\\Noselect") && !item.has("\\NonExistent");
        let view = VIEWS.iter().any(|flag| item.has(flag));
        if opens && !view && item.name != INBOX && left.iter().all(|l| l.name != item.name) {
            left.push(item);
        }
    }
    // A flag wins over a name, so it is looked at first for every role.
    let mut found: Vec<Option<Listed>> = ROLES.iter().map(|_| None).collect();
    for (role, (_, flag, _)) in ROLES.iter().enumerate().skip(1) {
        let at = left
            .iter()
            .position(|item| item.has(flag) && !item.has_other_role(flag));
        found[role] = at.map(|at| left.remove(at));
    }
    for (role, (_, _, names)) in ROLES.iter().enumerate().skip(1) {
        if found[role].is_none() {
            let at = names.iter().find_map(|name| {
                let same = |i: &Listed| {
                    i.top().is_some_and(|top| top.eq_ignore_ascii_case(name))
                        && !i.has_other_role("")
                };
                left.iter().position(same)
            });
            found[role] = at.map(|at| left.remove(at));
        }
    }
    let mut out = vec![Mailbox {
        name: INBOX.into(),
        folder: ROLES[0].0.into(),
        role: true,
    }];
    let mut others = Some(left);
    for (role, item) in found.into_iter().enumerate().skip(1) {
        if role == OTHERS {
            out.extend(others.take().into_iter().flatten().map(|item| Mailbox {
                name: item.name,
                folder: item.title,
                role: false,
            }));
        }
        out.extend(item.map(|item| Mailbox {
            name: item.name,
            folder: ROLES[role].0.into(),
            role: true,
        }));
    }
    out
}

/// Decodes the modified UTF-7 of IMAP4rev1, for example `Entw&APw-rfe`. A name that
/// does not follow it is shown as it is.
pub(super) fn decode(name: &str) -> Option<String> {
    const CONFIG: GeneralPurposeConfig = GeneralPurposeConfig::new()
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(DecodePaddingMode::RequireNone);
    const BASE64: GeneralPurpose = GeneralPurpose::new(&alphabet::IMAP_MUTF7, CONFIG);
    let mut out = String::new();
    let mut rest = name;
    while let Some((plain, tail)) = rest.split_once('&') {
        out.push_str(plain);
        let (code, tail) = tail.split_once('-')?;
        rest = tail;
        if code.is_empty() {
            out.push('&');
            continue;
        }
        let bytes = BASE64.decode(code).ok()?;
        let (pairs, remainder) = bytes.as_chunks::<2>();
        if !remainder.is_empty() {
            return None;
        }
        let units: Vec<_> = pairs.iter().copied().map(u16::from_be_bytes).collect();
        out.push_str(&String::from_utf16(&units).ok()?);
    }
    out.push_str(rest);
    Some(out)
}
