//! Short texts the user keeps to insert into messages. Each mailbox has its own list in its
//! encrypted settings, and none of it needs AI. docs/snippets.md describes the commands.
use super::{Error, Mailbox, Result, State, value};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const SETTING: &str = "snippets";
const MAX_SNIPPETS: usize = 100;
/// Limits in characters.
const MAX_NAME: usize = 80;
const MAX_TEXT: usize = 10_000;

/// What a new list holds, sorted by name. The user can change or delete these like any other.
const STARTERS: [(&str, &str); 3] = [
    ("Find a time", "What time works best for you?"),
    (
        "Follow up",
        "Just checking in. Is there anything else you need from me?",
    ),
    ("Thank you", "Thanks for the update."),
];

/// `{"op":"snippets","accountId":…,"action":…}`
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Command {
    account_id: String,
    #[serde(flatten)]
    action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
enum Action {
    List,
    /// Add a snippet, or replace the one with this ID and revision.
    Save {
        id: Option<String>,
        revision: Option<i64>,
        name: String,
        text: String,
    },
    Delete {
        id: String,
        revision: i64,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snippet {
    id: String,
    account_id: String,
    revision: i64,
    name: String,
    text: String,
}

/// Every success answers with the mailbox's whole list, sorted by name.
pub fn execute(state: &mut State, command: Command) -> Result<Value> {
    let Command { account_id, action } = command;
    let m = state.store.mailbox(&account_id)?;
    let mut all = load(m)?;
    match action {
        Action::List => return value(&all),
        Action::Save {
            id,
            revision,
            name,
            text,
        } => {
            let name = normalize_name(&name)?;
            let text = text
                .replace("\r\n", "\n")
                .replace(['\r', '\u{2028}', '\u{2029}'], "\n");
            if text.trim().is_empty() || text.chars().count() > MAX_TEXT || text.contains(deceptive)
            {
                return Err(Error::Invalid);
            }
            let (id, revision) = match (id, revision) {
                (None, None) => (spoke_store::random_id(), 1),
                (Some(id), Some(revision)) => (take(&mut all, &id, revision)?.id, revision + 1),
                _ => return Err(Error::Invalid),
            };
            if all.len() >= MAX_SNIPPETS {
                return Err(Error::Invalid);
            }
            if all.iter().any(|s| folded(&s.name) == folded(&name)) {
                return Err(Error::Conflict);
            }
            all.push(Snippet {
                id,
                account_id,
                revision,
                name,
                text,
            });
            all.sort_by_cached_key(|s| folded(&s.name));
        }
        Action::Delete { id, revision } => {
            take(&mut all, &id, revision)?;
        }
    }
    m.set(SETTING, &all)?;
    value(&all)
}

/// The first use saves the starters. That keeps their IDs, and lets the user empty the list.
fn load(m: &Mailbox) -> Result<Vec<Snippet>> {
    if let Some(saved) = m.get(SETTING)? {
        return Ok(saved);
    }
    let starters = STARTERS.map(|(name, text)| Snippet {
        id: spoke_store::random_id(),
        account_id: m.account.id.clone(),
        revision: 1,
        name: name.into(),
        text: text.into(),
    });
    m.set(SETTING, &starters)?;
    Ok(starters.into())
}

/// Take out a snippet if the caller has seen its latest revision. IDs are random, so one from
/// another mailbox, or from an earlier one with the same account ID, is never in the list.
fn take(all: &mut Vec<Snippet>, id: &str, revision: i64) -> Result<Snippet> {
    let at = all.iter().position(|s| s.id == id);
    let at = at.ok_or(Error::Unavailable)?;
    if all[at].revision != revision {
        return Err(Error::Conflict);
    }
    Ok(all.remove(at))
}

fn normalize_name(name: &str) -> Result<String> {
    // Check before splitting, since whitespace includes controls such as form feed.
    if name.contains(|c| c != '\r' && deceptive(c)) {
        return Err(Error::Invalid);
    }
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || name.chars().count() > MAX_NAME {
        return Err(Error::Invalid);
    }
    Ok(name)
}

/// Names that differ only in case count as the same.
fn folded(name: &str) -> String {
    name.to_lowercase()
}

/// Characters that could make a message read differently from how it looks here: control codes,
/// marks that reorder text, and invisible "tag" letters.
fn deceptive(c: char) -> bool {
    match c {
        '\n' | '\t' => false,
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{e0000}'..='\u{e007f}' => true,
        c => c.is_control(),
    }
}

#[test]
fn name_cleanup_rejects_hidden_controls_before_collapsing_whitespace() {
    for name in ["\u{b}Reply", "Quick\u{c}reply", "Reply\u{85}"] {
        assert_eq!(normalize_name(name), Err(Error::Invalid));
    }
    assert_eq!(
        normalize_name("\tQuick\r\n reply\u{a0}").unwrap(),
        "Quick reply"
    );
}
