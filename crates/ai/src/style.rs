use super::*;

// Accept one address, never infer which recipient was meant by a list.
pub(crate) fn mailbox(input: &str) -> Option<&str> {
    let s = input.trim();
    if s.contains([',', ';', '\r', '\n']) {
        return None;
    }
    let addr = if let Some((name, end)) = s.split_once('<') {
        if name.contains(['@', '>']) {
            return None;
        }
        end.strip_suffix('>')?.trim()
    } else {
        s
    };
    let (local, domain) = addr.split_once('@')?;
    (!local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && !addr.contains(['<', '>'])
        && !addr.chars().any(|c| c.is_whitespace() || c.is_control()))
    .then_some(addr)
}
pub(crate) fn own_address(account: &Account, address: &str) -> bool {
    account.email.eq_ignore_ascii_case(address)
        || account
            .aliases
            .iter()
            .any(|a| a.eq_ignore_ascii_case(address))
}

fn client_signature(line: &str) -> bool {
    let Some(client) = ["sent with ", "sent via ", "sent using "]
        .into_iter()
        .find_map(|prefix| line.strip_prefix(prefix))
    else {
        return line.starts_with("sent from ") || line.starts_with("get outlook");
    };
    [
        "proton",
        "spark",
        "superhuman",
        "outlook",
        "yahoo mail",
        "gmail",
    ]
    .iter()
    .any(|&name| client.starts_with(name))
}

fn forward_or_signature(line: &str) -> bool {
    let marker = line.trim_start_matches([' ', '*', '_', '-', '=']);
    let header = marker.split_once(':').map(|(key, _)| key.trim_end());
    header == Some("from")
        || matches!(
            header
                .unwrap_or(marker)
                .trim_end_matches([' ', '*', '_', '-', '=']),
            "original message"
                | "forwarded message"
                | "begin forwarded message"
                | "forwarded conversation"
        )
        || marker.starts_with("forwarded by ")
        || client_signature(line)
}

fn boundary(line: &str) -> bool {
    line.starts_with(['>', '|', '<'])
        || line == "-"
        || line.starts_with("--")
        || line.starts_with("___")
        || forward_or_signature(line)
        || attribution(line)
        || line.starts_with("on ") && line.contains(" wrote:")
}

fn attribution(line: &str) -> bool {
    let Some(author) = line.strip_suffix(':').map(str::trim_end) else {
        return false;
    };
    author.ends_with("wrote") || localized_attribution(author)
}

pub(crate) fn localized_attribution(author: &str) -> bool {
    author.ends_with(" a écrit")
        || author.ends_with(" escribió")
        || author.ends_with(" ha scritto")
        || author.starts_with("am ") && author.contains(" schrieb ")
}

// The handoff also excludes ambiguous mentions of history. It can send whole
// lines, whereas style learning only counts the opening greeting.
pub(crate) fn original_text<'a>(text: &'a str, signature: &str) -> impl Iterator<Item = &'a str> {
    let signature = signature.lines().map(str::trim).find(|s| !s.is_empty());
    text.lines()
        .map(str::trim)
        .take_while(move |line| {
            let lower = local::plain(line);
            !(boundary(lower.trim())
                || signature == Some(*line)
                || lower.contains("original message")
                || lower.contains("forwarded message")
                || lower.starts_with("on ") && lower.contains(" wrote"))
        })
        .filter(|s| !s.is_empty())
}

fn opening_lines(text: &str) -> impl Iterator<Item = String> + Clone + '_ {
    text.split(['\r', '\n', '\u{2028}', '\u{2029}'])
        .map(local::plain)
        .filter(|line| !line.trim().is_empty())
}

fn opening(message: &Message, account: &Account) -> Option<String> {
    let mut lines = opening_lines(local::before_quote(message));
    let first = lines.next()?;
    let line = first.trim();
    if boundary(line) {
        return None;
    }

    // A mobile client can wrap a forward marker or its own signature.
    // Don't apply the broader attribution check to joined lines. A short
    // reply such as "Sent" can sit just above "On Monday, Lee wrote:".
    let marker = line.trim_start_matches([' ', '*', '_', '-', '=']);
    if matches!(
        marker.split_whitespace().next(),
        Some("begin" | "forwarded" | "original" | "get" | "sent")
    ) {
        let mut joined = line.to_owned();
        for part in lines.clone().take(2) {
            joined.push(' ');
            joined.push_str(part.trim());
            if forward_or_signature(&joined) {
                return None;
            }
        }
    }

    // Gmail and Apple Mail wrap long attributions before the sender or
    // "wrote:". Don't consume a complete reply such as "On it!" above one.
    if line.starts_with("on ")
        && line.contains(|c: char| c.is_ascii_digit() || c == '@' || c == ',')
        && !line.ends_with(['.', '!', '?'])
        && lines.clone().take(2).any(|part| {
            let part = part.trim();
            !part.starts_with("on ") && attribution(part)
        })
    {
        return None;
    }

    // Match the whole configured block. Its first line may itself be a
    // perfectly good reply, e.g. "Thanks!" above a separate signature.
    let mut signature = opening_lines(&account.signature);
    if signature.next().is_some_and(|s| s.trim() == line)
        && signature.all(|s| lines.next().is_some_and(|next| next.trim() == s.trim()))
    {
        return None;
    }
    Some(first)
}

fn sent(message: &Message) -> bool {
    !local::discarded(message)
        && !message.folder.eq_ignore_ascii_case("drafts")
        && !message.folder.eq_ignore_ascii_case("outbox")
        && !message
            .labels
            .iter()
            .any(|l| matches!(l.as_str(), "DRAFT" | "TRASH" | "SPAM"))
        && (message.folder.eq_ignore_ascii_case("sent")
            || message.folder.eq_ignore_ascii_case("sentitems")
            || message.labels.iter().any(|l| l == "SENT"))
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Greeting {
    #[default]
    None,
    Hi,
    Hello,
    Hey,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StyleProfile {
    account_id: String,
    recipient: Option<String>,
    pub greeting: Greeting,
    pub paragraph_break: bool,
    pub examples: Vec<Greeting>,
}

impl StyleProfile {
    pub fn account_id(&self) -> &str {
        &self.account_id
    }
    pub fn recipient(&self) -> Option<&str> {
        self.recipient.as_deref()
    }
    pub fn derive(
        account: &Account,
        selected_sent: &[Message],
        recipient: Option<&str>,
        consent: bool,
    ) -> Result<Self> {
        if !consent {
            return Err(Error::Denied);
        }
        if selected_sent.is_empty() {
            return Err(Error::Empty);
        }
        if account.id.trim().is_empty() || selected_sent.len() > 50 {
            return Err(Error::Scope);
        }
        let recipient = recipient
            .map(|s| mailbox(s).map(str::to_ascii_lowercase).ok_or(Error::Scope))
            .transpose()?;
        let mut examples = Vec::new();
        let mut breaks = 0;
        for m in selected_sent {
            if account.id != m.account_id
                || !mailbox(&m.from).is_some_and(|a| own_address(account, a))
                || !sent(m)
                || recipient.as_ref().is_some_and(|r| {
                    m.to.len() != 1
                        || !m.cc.is_empty()
                        || !m.bcc.is_empty()
                        || !mailbox(&m.to[0]).is_some_and(|to| to.eq_ignore_ascii_case(r))
                })
            {
                return Err(Error::Scope);
            }
            let Some(line) = opening(m, account) else {
                continue;
            };
            let word = line
                .trim()
                .split([' ', ',', '!'])
                .next()
                .unwrap_or_default();
            let greeting = match word {
                "hello" => Greeting::Hello,
                "hey" => Greeting::Hey,
                "hi" => Greeting::Hi,
                _ => Greeting::None,
            };
            // Retain only the greeting class, never names or free-form examples.
            examples.push(greeting);
            if greeting != Greeting::None && line.split_whitespace().count() <= 3 {
                breaks += 1;
            }
        }
        let greeting = *examples
            .iter()
            .max_by_key(|g| examples.iter().filter(|x| x == g).count())
            .ok_or(Error::Empty)?;
        Ok(Self {
            account_id: account.id.clone(),
            recipient,
            greeting,
            paragraph_break: breaks * 2 >= examples.len(),
            examples,
        })
    }
    /// Whether this profile may shape a draft. One that was learned from mail
    /// to a person is only used for mail to that person alone.
    pub fn matches(&self, account: &Account, draft: &Draft) -> bool {
        self.check(account, draft).is_ok()
    }
    pub(crate) fn check(&self, account: &Account, draft: &Draft) -> Result<()> {
        if self.account_id != account.id
            || draft.account_id != account.id
            || self.recipient.as_ref().is_some_and(|r| {
                !draft.cc.trim().is_empty()
                    || !draft.bcc.trim().is_empty()
                    || !mailbox(&draft.to).is_some_and(|a| a.eq_ignore_ascii_case(r))
            })
        {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

/// Picks the recipient's own profile, else the one for the whole account.
pub fn profile_for<'a>(
    profiles: &'a [StyleProfile],
    account: &Account,
    draft: &Draft,
) -> Option<&'a StyleProfile> {
    let fitting = profiles.iter().filter(|p| p.matches(account, draft));
    fitting.max_by_key(|p| p.recipient.is_some())
}

pub(crate) fn format_body(line: &str, style: Option<&StyleProfile>) -> String {
    let Some(p) = style else { return line.into() };
    let greeting = match p.greeting {
        Greeting::Hi => "Hi,",
        Greeting::Hey => "Hey,",
        Greeting::Hello => "Hello,",
        Greeting::None => return line.into(),
    };
    let sep = if p.paragraph_break { "\n\n" } else { " " };
    format!("{greeting}{sep}{line}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use spoke_model::{BodyRun, Provider};

    fn account() -> Account {
        Account {
            id: "work".into(),
            email: "pat@example.test".into(),
            aliases: vec!["team@example.test".into()],
            name: "Pat".into(),
            provider: Provider::Gmail,
            signature: "Thanks!\nPat\nExample Co".into(),
            sample: true,
        }
    }

    fn example(body: &str) -> Message {
        Message {
            account_id: "work".into(),
            from: "Pat <TEAM@example.test>".into(),
            to: vec!["Lee <lee@example.test>".into()],
            folder: "sent".into(),
            body: body.into(),
            ..Default::default()
        }
    }

    #[test]
    fn skips_history_forwards_and_client_signatures() {
        for body in [
            "On Tue, Jun 2, 2026 at 9:30 AM\r\nLee <lee@example.test>\r\nwrote:\r\nHey",
            "Le 2 juin 2026, Lee a écrit\u{a0}:\nBonjour",
            "Am 2. Juni schrieb Lee <lee@example.test>:\nHallo",
            "\u{feff}\u{200b}＞ Hello",
            "*From:* Lee\n*Sent:* Monday\nHello",
            "Begin forwarded message:\nFrom: Lee\nHey",
            "Forwarded message: Hello",
            "— Forwarded by Lee —\nHi",
            "=== Forwarded conversation ===\nHey",
            "-----Original Message-----\nHello",
            "—\nPat\nExample Co",
            "Sent\u{a0}from my iPhone",
            "Get Outlook for Android",
            "Sent with Proton Mail secure email.",
            "Sent via Superhuman",
            "\u{200e}Thanks!\r\n\r\nPat\r\nExample Co\r\n> Hi",
        ] {
            assert_eq!(
                StyleProfile::derive(&account(), &[example(body)], None, true),
                Err(Error::Empty),
                "{body:?}"
            );
        }
    }

    #[test]
    fn wrapped_mobile_forwards_and_signatures_are_not_examples() {
        let mut account = account();
        account.signature = "Hello,\u{2028}Pat\rExample Co".into();
        let forward = "Begin forwarded\r\nmessage:\r\nFrom: Lee\r\nHey";
        for body in [
            forward,
            "— Forwarded\u{2028}message —\nHello",
            "Sent\r\nfrom my iPhone\r\nBegin forwarded message:\r\nHey",
            "Sent\nwith\nProton Mail\n> Hello",
            "Get\u{2029}Outlook for iOS\nFrom: Lee\nHi",
            "Hello,\nPat\nExample Co\n> Hey",
        ] {
            assert_eq!(
                StyleProfile::derive(&account, &[example(body)], None, true),
                Err(Error::Empty),
                "{body:?}"
            );
        }
        let replies = [
            example(&format!("Hi!\n{forward}")),
            example("Sent\nOn Monday, Lee wrote:\n> Hey"),
            example("Sent with\na courier."),
        ];
        let profile = StyleProfile::derive(&account, &replies, None, true).unwrap();
        assert_eq!(
            profile.examples,
            [Greeting::Hi, Greeting::None, Greeting::None]
        );
    }

    #[test]
    fn keeps_short_replies_above_history_and_signatures() {
        let selected = [
            example("Thanks!"),
            example("On it!\nOn Tue, Jun 2, 2026, Lee wrote:\n> Hey"),
            example("Hi, see the forwarded message.\n-----Original Message-----\nHello"),
            example("Hey!\n\nThanks!\nPat\nExample Co"),
            example("Sent via courier."),
            example("Sent with Spark"),
        ];
        let profile = StyleProfile::derive(&account(), &selected, None, true).unwrap();
        assert_eq!(
            profile.examples,
            [
                Greeting::None,
                Greeting::None,
                Greeting::Hi,
                Greeting::Hey,
                Greeting::None
            ]
        );
    }

    #[test]
    fn honors_utf16_blockquotes_without_visible_markers() {
        let mut quoted = example("Hello");
        quoted.body_runs.push(BodyRun {
            start: 0,
            length: 5,
            style: 16 | 1,
        });
        let mut reply = example("👋\nHello");
        reply.body_runs.push(BodyRun {
            start: 3,
            length: 5,
            style: 16,
        });
        assert_eq!(local::before_quote(&reply), "👋\n");
        let profile = StyleProfile::derive(&account(), &[quoted, reply], None, true).unwrap();
        assert_eq!(profile.examples, [Greeting::None]);
    }

    #[test]
    fn checks_every_sent_example_and_the_draft_account() {
        let account = account();
        let recipient = Some("lee@example.test");
        let good = example("Hey");
        let mut copy = example("> Hello");
        copy.bcc.push("other@example.test".into());
        assert_eq!(
            StyleProfile::derive(&account, &[good.clone(), copy], recipient, true),
            Err(Error::Scope)
        );
        for label in ["DRAFT", "TRASH", "SPAM"] {
            let mut conflicting = good.clone();
            conflicting.labels = vec!["SENT".into(), label.into()];
            assert_eq!(
                StyleProfile::derive(&account, &[conflicting], None, true),
                Err(Error::Scope)
            );
        }
        let mut draft = Draft {
            account_id: "personal".into(),
            to: "lee@example.test".into(),
            ..Default::default()
        };
        let profile = StyleProfile::derive(&account, &[good], recipient, true).unwrap();
        assert!(!profile.matches(&account, &draft));
        draft.account_id = account.id.clone();
        assert!(profile.matches(&account, &draft));
    }
}
