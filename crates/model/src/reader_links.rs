//! Link slots in saved HTML and the matching destinations in its text copy.
use url::Url;

pub const MAX_TARGETS: usize = 32;
const MAX_TARGET_BYTES: usize = 2048;

/// Check the decoded spelling before a URL parser can discard credentials,
/// default ports or extra slashes. Store the original spelling in the slot.
pub fn valid_target(href: &str) -> bool {
    target(href).is_some()
}

fn target(href: &str) -> Option<Url> {
    let rest = href.strip_prefix("https://")?;
    if href.len() > MAX_TARGET_BYTES
        || !href.bytes().all(|b| b.is_ascii_graphic())
        || href.contains(['#', '\\', '"', '<', '>'])
    {
        return None;
    }
    let host = rest.split(['/', '?']).next()?;
    if host.len() > 253
        || !host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return None;
    }
    let url = Url::parse(href).ok()?;
    url.host_str()?.eq_ignore_ascii_case(host).then_some(url)
}

/// Version one could hide an action while leaving the other links intact.
/// Text derived from HTML uses "Label <https://…>". A sender's own text
/// alternative can contain different links, so look for a shared destination
/// when both copies have links. A normalized text URL need not be a valid
/// original href. A match here can request a new read, never a new link.
pub(crate) fn missing_action(body: &str, layout: &str, slots: &[String]) -> bool {
    if slots.len() > MAX_TARGETS || !body.contains(" <https://") {
        return false;
    }
    // Repeated buttons can share one slot. Count the actual links, including
    // repetitions, before comparing the normalized destinations.
    let mut uses = [0usize; MAX_TARGETS];
    for link in layout.split("<a data-spoke-link=\"").skip(1) {
        if let Some((slot, _)) = link.split_once("\">")
            && let Ok(i) = slot.parse::<usize>()
            && let Some(count) = uses.get_mut(i)
        {
            *count += 1;
        }
    }
    let mut saved = std::collections::HashMap::<Url, usize>::new();
    for (href, count) in slots.iter().zip(uses) {
        if let Some(url) = target(href) {
            *saved.entry(url).or_default() += count;
        }
    }
    let mut shared = slots.is_empty();
    let mut missing = false;
    for url in body
        .split(" <")
        .skip(1)
        .filter(|rest| rest.starts_with("https://"))
        .take(crate::MAX_BODY_RUNS)
        .filter_map(|rest| rest.split_once('>').and_then(|(href, _)| target(href)))
    {
        if let Some(count) = saved.get_mut(&url) {
            shared = true;
            if *count == 0 {
                return true;
            }
            *count -= 1;
        } else if slots.len() < MAX_TARGETS {
            missing = true;
        }
        if shared && missing {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_compared_by_destination_without_rewriting_the_stored_url() {
        let saved = vec![
            "https://Shop.example.org?item=2".to_string(),
            "https://shop.example.org/View".to_string(),
        ];
        let body =
            "Items <https://shop.example.org/?item=2>\nOrder <https://shop.example.org/View>";
        let layout = r#"<a data-spoke-link="0">Items</a><a data-spoke-link="1">Order</a>"#;
        assert!(!missing_action(body, layout, &saved));
        assert!(missing_action(
            &body.replace("View", "view"),
            layout,
            &saved
        ));
        assert!(missing_action(
            &body.replace("item=2", "item=3"),
            layout,
            &saved
        ));
        assert!(!missing_action(
            "Unsubscribe <https://other.example.org/t>",
            layout,
            &saved
        ));
        assert_eq!(saved[0], "https://Shop.example.org?item=2");
    }

    #[test]
    fn repeated_products_do_not_hide_a_missing_receipt_action() {
        let saved = vec!["https://shop.example.org/items".to_string()];
        let items = "Item <https://shop.example.org/items>\n".repeat(40);
        let layout = r#"<a data-spoke-link="0">Item</a>"#.repeat(40);
        assert!(!missing_action(&items, &layout, &saved));
        for route in ["items", "view"] {
            let body = format!("{items}View order <https://shop.example.org/{route}>");
            assert!(missing_action(&body, &layout, &saved));
        }
    }

    #[test]
    fn only_eligible_urls_in_the_saved_text_count_as_missing_actions() {
        for invalid in [
            "",
            "!",
            "ex ample.org",
            "shop.example.org#info",
            "shop.example.org:443",
            "shop.example.org\\order",
            "shop.example.org/\"view\"",
            "name@shop.example.org",
            &"a".repeat(MAX_TARGET_BYTES),
        ] {
            assert!(!missing_action(
                &format!("View receipt <https://{invalid}>"),
                "<p>Order</p>",
                &[]
            ));
        }
    }

    #[test]
    fn full_link_table_cannot_recover_an_additional_destination() {
        let mut slots: Vec<_> = (0..MAX_TARGETS)
            .map(|i| format!("https://shop.example.org/{i}"))
            .collect();
        let layout = r#"<a data-spoke-link="0">Order</a>"#;
        let text =
            "Order <https://shop.example.org/0>\nView receipt <https://shop.example.org/view>";
        assert!(!missing_action(text, layout, &slots));
        slots.pop();
        assert!(missing_action(text, layout, &slots));
    }
}
