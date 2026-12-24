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

// Plain text only. Stop at attribution, forwarding, quoted lines and common
// mobile or desktop signature boundaries, even if a reply is interleaved.
pub(crate) fn original_text<'a>(text: &'a str, signature: &str) -> impl Iterator<Item = &'a str> {
    let signature = signature.lines().map(str::trim).find(|s| !s.is_empty());
    text.lines()
        .map(str::trim)
        .take_while(move |line| {
            let lower = line.to_ascii_lowercase();
            !(line.starts_with(['>', '|', '<'])
                || line.starts_with("--")
                || line.starts_with("___")
                || signature == Some(*line)
                || lower.starts_with("from:")
                || lower.starts_with("sent from ")
                || lower.starts_with("get outlook")
                || lower.contains("original message")
                || lower.contains("forwarded message")
                || lower.ends_with("wrote:")
                || lower.starts_with("on ") && lower.contains(" wrote"))
        })
        .filter(|s| !s.is_empty())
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
                || !(m.folder.eq_ignore_ascii_case("sent")
                    || m.folder.eq_ignore_ascii_case("sentitems")
                    || m.labels.iter().any(|l| l == "SENT"))
                || recipient.as_ref().is_some_and(|r| {
                    m.to.len() != 1
                        || !m.cc.is_empty()
                        || !mailbox(&m.to[0]).is_some_and(|to| to.eq_ignore_ascii_case(r))
                })
            {
                return Err(Error::Scope);
            }
            let Some(line) = original_text(&m.body, &account.signature).next() else {
                continue;
            };
            let word = line
                .split([' ', ',', '!'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            let greeting = match word.as_str() {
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
