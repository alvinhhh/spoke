//! Coarse load categories, kept in step with services/opens/worker.mjs.

/// Every category the protocol may report.
#[cfg(test)]
pub const ALL: [&str; 7] = [
    "unknown", "phone", "tablet", "computer", "proxy", "scanner", "agent",
];

const PROXIES: [&str; 2] = ["imageproxy", "mailproxy"];
const AGENTS: [&str; 5] = [
    "chatgpt-user",
    "claude-user",
    "perplexity-user",
    "mistralai-user",
    "gemini-deep-research",
];
const SCANNER_SUFFIXES: [&str; 3] = ["crawler", "spider", "scanner"];
const SCANNERS: [&str; 5] = [
    "barracuda sentinel",
    "bingpreview",
    "censysinspect",
    "facebookexternalhit",
    "skypeuripreview",
];
// Automation without a stated purpose, and devices outside the categories.
const UNCLASSIFIED: [&str; 9] = [
    "headless",
    "phantomjs",
    "puppeteer",
    "playwright",
    "selenium",
    "lighthouse",
    "powershell",
    "+http:",
    "+https:",
];
const OTHER_DEVICES: [&str; 6] = ["xbox", "smarttv", "smart-tv", "crkey", "tesla", "vr"];

fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The text before each occurrence of `marker` that ends at a word boundary.
fn endings<'a>(text: &'a str, marker: &'a str) -> impl Iterator<Item = &'a str> {
    text.match_indices(marker)
        .filter(move |(at, _)| !text[at + marker.len()..].starts_with(word_char))
        .map(move |(at, _)| &text[..at])
}

fn suffix(text: &str, marker: &str) -> bool {
    endings(text, marker).next().is_some()
}

fn word(text: &str, marker: &str) -> bool {
    endings(text, marker).any(|before| !before.ends_with(word_char))
}

// Cubot is a phone brand.
fn bot(text: &str) -> bool {
    endings(text, "bot").any(|before| {
        before
            .strip_suffix("cu")
            .is_none_or(|brand| brand.ends_with(word_char))
    })
}

fn x11_linux(text: &str) -> bool {
    text.match_indices("x11;")
        .any(|(at, x11)| !text[..at].ends_with(word_char) && word(&text[at + x11.len()..], "linux"))
}

/// Only explicit markers count. Anything ambiguous stays unknown. The static
/// result cannot borrow from the header, so the raw value goes no further.
pub fn classify(agent: &str) -> &'static str {
    if agent.is_empty() || agent.len() > 512 {
        return "unknown";
    }
    let agent = agent.to_ascii_lowercase();
    let has = |marker: &str| word(&agent, marker);
    if PROXIES.iter().any(|m| suffix(&agent, m)) {
        return "proxy";
    }
    // Agents first: their contact URLs often contain "bot".
    if AGENTS.iter().any(|m| has(m)) {
        return "agent";
    }
    if bot(&agent)
        || SCANNER_SUFFIXES.iter().any(|m| suffix(&agent, m))
        || SCANNERS.iter().any(|m| has(m))
    {
        return "scanner";
    }
    if UNCLASSIFIED.iter().any(|m| agent.contains(m)) || OTHER_DEVICES.iter().any(|m| has(m)) {
        return "unknown";
    }
    let android = has("android");
    if has("ipad") || (android && has("tablet")) {
        return "tablet";
    }
    if has("iphone") || has("windows phone") {
        return "phone";
    }
    // Android without "Mobile" may be a tablet, a television or an app.
    if android {
        return if has("mobile") { "phone" } else { "unknown" };
    }
    if has("windows nt") || has("macintosh") || has("cros") || x11_linux(&agent) {
        return "computer";
    }
    "unknown"
}

#[cfg(test)]
mod tests {
    use super::*;

    // The same samples as services/opens/worker.test.mjs, plus word boundaries.
    #[test]
    fn sources_come_only_from_explicit_markers() {
        let long = format!("GoogleImageProxy {}", "x".repeat(512));
        let cases: [(&str, &[&str]); 7] = [
            (
                "proxy",
                &[
                    "Mozilla/5.0 (Windows NT 5.1; rv:11.0) Gecko Firefox/11.0 (via ggpht.com GoogleImageProxy)",
                    "YahooMailProxy; https://help.yahoo.com/kb/yahoo-mail-proxy-SLN28749.html",
                    "GoogleImageProxy (iPhone) ChatGPT-User/1.0 Googlebot/2.1",
                ],
            ),
            (
                "agent",
                &[
                    "Mozilla/5.0 AppleWebKit/537.36; compatible; ChatGPT-User/1.0; +https://openai.com/bot",
                    "Mozilla/5.0 (compatible; Claude-User/1.0; +https://example.com/bot)",
                    "Mozilla/5.0 (Macintosh) Perplexity-User/1.0; +https://perplexity.ai/perplexity-user",
                ],
            ),
            (
                "scanner",
                &[
                    "Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)",
                    "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) (compatible; bingbot/2.0)",
                    "Slackbot-LinkExpanding 1.0 (+https://api.slack.com/robots)",
                    "Mozilla/5.0 (Windows NT 6.1; WOW64) Safari/537.36 BingPreview/1.0b",
                    "Barracuda Sentinel (EE)",
                    "facebookexternalhit/1.1",
                    "ExampleScanner/1.0 (Windows NT 10.0)",
                    "notcubot/1.0",
                ],
            ),
            (
                "tablet",
                &[
                    "Mozilla/5.0 (iPad; CPU OS 17_0 like Mac OS X) AppleWebKit/605.1.15 Mobile/15E148",
                    "Mozilla/5.0 (Android 14; Tablet; rv:130.0) Gecko/130.0 Firefox/130.0",
                ],
            ),
            (
                "phone",
                &[
                    "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) Mobile/15E148",
                    "Mozilla/5.0 (Linux; Android 10; K) Chrome/130.0.0.0 Mobile Safari/537.36",
                    "Mozilla/5.0 (Linux; Android 11; CUBOT NOTE 20) Chrome/130.0 Mobile Safari/537.36",
                ],
            ),
            (
                "computer",
                &[
                    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/130.0.0.0 Safari/537.36",
                    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15",
                    "Mozilla/5.0 (X11; Ubuntu; Linux x86_64; rv:130.0) Gecko/20100101 Firefox/130.0",
                    "Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) Chrome/130.0.0.0 Safari/537.36",
                    "Mozilla/4.0 (compatible; MSIE 7.0; Windows NT 10.0; Tablet PC 2.0)",
                ],
            ),
            (
                "unknown",
                &[
                    "",
                    "Mozilla/5.0",
                    "curl/8.0",
                    "python-requests/2.32",
                    "iPhoneish/1.0",
                    "Linux x86_64; X11",
                    "Mozilla/5.0 (Linux; Android 14; K) Chrome/130.0.0.0 Safari/537.36",
                    "Dalvik/2.1.0 (Linux; U; Android 14; Pixel)",
                    "Mozilla/5.0 (X11; Linux x86_64) HeadlessChrome/130.0.0.0 Safari/537.36",
                    "Mozilla/5.0 (Windows NT 10.0; en-US) WindowsPowerShell/5.1",
                    "Mozilla/5.0 (Windows NT 10.0; Example/1.0; +https://example.com/fetch)",
                    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; Xbox; Xbox One) Edge/44.0",
                    &long,
                ],
            ),
        ];
        for (source, agents) in cases {
            assert!(ALL.contains(&source));
            for agent in agents {
                assert_eq!(classify(agent), source, "{agent}");
            }
        }
    }
}
