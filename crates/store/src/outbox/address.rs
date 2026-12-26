//! People are compared by address. Display names, comments and letter case do not count.
use spoke_model::Account;

/// The addresses in a To, Cc or From field, lower case. Separators may be part of a quoted name.
pub(super) fn addresses(field: &str) -> Vec<String> {
    let mut found = Vec::new();
    let (mut plain, mut bracketed) = (String::new(), None::<String>);
    let (mut quoted, mut escaped, mut inside, mut literal, mut comment) =
        (false, false, false, false, 0_usize);
    let mut finish = |plain: &mut String, bracketed: &mut Option<String>| {
        let text = bracketed.take().unwrap_or_else(|| plain.clone());
        plain.clear();
        found.extend(canonical(&text));
    };
    for c in field.chars() {
        let part = if inside {
            bracketed.get_or_insert_default()
        } else {
            &mut plain
        };
        match c {
            _ if escaped => {
                escaped = false;
                if comment == 0 {
                    part.push(c)
                }
            }
            '\\' if quoted || comment > 0 => escaped = true,
            '"' if comment == 0 => {
                quoted = !quoted;
                part.push(c)
            }
            _ if quoted => part.push(c),
            '(' => comment += 1,
            ')' if comment > 0 => comment -= 1,
            _ if comment > 0 => {}
            '<' => {
                inside = true;
                bracketed = Some(String::new())
            }
            '>' => inside = false,
            '[' | ']' => {
                literal = c == '[';
                part.push(c)
            }
            ',' | ';' if !inside => finish(&mut plain, &mut bracketed),
            // The label of a group such as `Team: a@example.org, b@example.org;`
            ':' if !inside && !literal => plain.clear(),
            _ => part.push(c),
        }
    }
    finish(&mut plain, &mut bracketed);
    if quoted {
        // An unmatched quote is just a character.
        return addresses(&field.replace('"', ""));
    }
    found
}

/// The addresses of a field that consists of plain entries only, such as `a@x.example` or
/// `Name <a@x.example>`. `None` for anything else, because nothing may get lost in a comparison.
pub(crate) fn strict(field: &str) -> Option<Vec<String>> {
    if field.trim().is_empty() {
        return Some(vec![]);
    }
    let mut quoted = false;
    let entries = field.split(|c| {
        quoted ^= c == '"';
        !quoted && matches!(c, ',' | ';')
    });
    let found = entries
        .map(|entry| {
            let address = match entry.split_once('<') {
                Some((name, _)) if name.contains(['@', '>']) => return None,
                Some((_, rest)) => rest.trim_end().strip_suffix('>')?,
                None => entry,
            };
            canonical(address).filter(|a| {
                a.is_ascii()
                    && a.matches('@').count() == 1
                    && !a.contains(['<', '>', '"', ':', '(', ')', '\\'])
            })
        })
        .collect::<Option<Vec<_>>>()?;
    (!quoted).then_some(found)
}

fn canonical(text: &str) -> Option<String> {
    let (local, domain) = text.trim().rsplit_once('@')?;
    let spaced = |s: &str| s.contains(|c: char| c.is_whitespace() || c.is_control());
    if local.is_empty() || domain.is_empty() || spaced(domain) {
        return None;
    }
    if spaced(local) && !local.starts_with('"') {
        return None;
    }
    Some(format!("{local}@{domain}").to_lowercase())
}

fn configured(account: &Account) -> impl Iterator<Item = &String> {
    std::iter::once(&account.email).chain(&account.aliases)
}
/// The configured spelling of `address`, if it belongs to the account.
pub(super) fn own<'a>(account: &'a Account, address: &str) -> Option<&'a str> {
    let [address] = &addresses(address)[..] else {
        return None;
    };
    configured(account)
        .find(|own| addresses(own).first() == Some(address))
        .map(String::as_str)
}
pub(super) fn all_own(account: &Account) -> Vec<String> {
    configured(account).flat_map(|a| addresses(a)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_groups_and_comments_are_not_addresses() {
        for (field, expected) in [
            ("maya@paper.example", vec!["maya@paper.example"]),
            (
                "Maya Patel <Maya@Paper.example>; bob@x.example",
                vec!["maya@paper.example", "bob@x.example"],
            ),
            (
                r#""Patel, Maya" <maya@paper.example>, "b@d; \"x\"" <bob@x.example>"#,
                vec!["maya@paper.example", "bob@x.example"],
            ),
            (
                "Patel, Maya <maya@paper.example>",
                vec!["maya@paper.example"],
            ),
            ("me@home <maya@paper.example>", vec!["maya@paper.example"]),
            (
                "maya@paper.example (Maya, or m@old.example)",
                vec!["maya@paper.example"],
            ),
            (
                "Team: a@x.example, B <b@x.example>;",
                vec!["a@x.example", "b@x.example"],
            ),
            (r#""two words"@x.example"#, vec![r#""two words"@x.example"#]),
            ("a@[IPv6:2001:db8::1]", vec!["a@[ipv6:2001:db8::1]"]),
            // What older builds stored after splitting a quoted name at its comma.
            (r#"maya" <maya@paper.example>"#, vec!["maya@paper.example"]),
            (r#""patel"#, vec![]),
            ("< maya@paper.example >", vec!["maya@paper.example"]),
            ("maya, @x.example, maya@, a b@x.example, <>, ;", vec![]),
            ("", vec![]),
        ] {
            assert_eq!(addresses(field), expected, "{field}");
        }
    }

    #[test]
    fn a_strict_list_is_complete_or_refused() {
        for (field, expected) in [
            ("", vec![]),
            (" ", vec![]),
            ("Maya@paper.example", vec!["maya@paper.example"]),
            (
                r#""Chen, Maya" <maya@paper.example> ; b@x.example"#,
                vec!["maya@paper.example", "b@x.example"],
            ),
            ("O'Hara <o'hara+a@x.example>", vec!["o'hara+a@x.example"]),
        ] {
            let expected = expected.into_iter().map(str::to_owned).collect();
            assert_eq!(strict(field), Some(expected), "{field}");
        }
        for field in [
            "Maya",
            "maya@paper.example,",
            ", maya@paper.example",
            "maya@paper.example b@x.example",
            "Maya <maya@paper.example",
            "Maya <maya@paper.example> b@x.example",
            "b@x.example <maya@paper.example>",
            r#""Maya <maya@paper.example>"#,
            r#""a <b@x.example>" <maya@paper.example>"#,
            r#""two words"@x.example"#,
            "maya@paper.example (Maya)",
            "Team: a@x.example, b@x.example;",
            "a@b@x.example",
            "maya@",
            "é@x.example",
        ] {
            assert_eq!(strict(field), None, "{field}");
        }
    }

    #[test]
    fn own_addresses_keep_the_configured_spelling() {
        let account = Account {
            id: "work".into(),
            provider: spoke_model::Provider::Gmail,
            email: "Alex@Northwind.example".into(),
            name: "Alex".into(),
            aliases: vec!["studio@northwind.example".into()],
            signature: String::new(),
            sample: false,
        };
        for (address, expected) in [
            ("alex@northwind.EXAMPLE", Some("Alex@Northwind.example")),
            (
                "Studio <STUDIO@northwind.example>",
                Some("studio@northwind.example"),
            ),
            ("alex@northwind.example.org", None),
            ("alex@northwind.example <mallory@else.example>", None),
            ("alex@northwind.example, mallory@else.example", None),
            ("Alex", None),
            ("", None),
        ] {
            assert_eq!(own(&account, address), expected, "{address}");
        }
    }
}
