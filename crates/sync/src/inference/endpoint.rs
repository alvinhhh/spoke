use super::{Endpoint, Error, Provider, Result};
use url::{Host, Position, Url};

impl Provider {
    fn fixed_base(self) -> Option<&'static str> {
        Some(match self {
            Self::Openai => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com/v1",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta/openai",
            Self::Mistral => "https://api.mistral.ai/v1",
            Self::Xai => "https://api.x.ai/v1",
            Self::Deepseek => "https://api.deepseek.com",
            Self::Ollama => "http://127.0.0.1:11434/v1",
            Self::LmStudio => "http://127.0.0.1:1234/v1",
            Self::OpenaiCompatible | Self::AnthropicCompatible => return None,
        })
    }
}

impl Endpoint {
    /// Normalize the API prefix and require a valid selected model.
    pub fn validated(self) -> Result<Self> {
        if self.model.is_empty() {
            return Err(Error::Invalid);
        }
        self.validated_for_discovery()
    }

    /// As for `validated`, except the model may be empty before discovery.
    pub fn validated_for_discovery(mut self) -> Result<Self> {
        let (base, local) = self.base()?;
        if !self.model.is_empty() && !valid_model(&self.model, local) {
            return Err(Error::Invalid);
        }
        self.base_url = base;
        Ok(self)
    }

    /// True only for a valid loopback base. Does not attest to where a daemon runs a model.
    pub fn local(&self) -> bool {
        matches!(self.base(), Ok((_, true)))
    }

    fn base(&self) -> Result<(String, bool)> {
        let fixed = self.provider.fixed_base();
        let raw = if self.base_url.is_empty() {
            fixed.ok_or(Error::Invalid)?
        } else {
            &self.base_url
        };
        // URL parsing alone can erase empty userinfo, dot segments, unusual IP
        // spellings or whitespace. Check the original spelling before normalization.
        if raw.len() > 1024
            || !raw.bytes().all(|b| b.is_ascii_graphic())
            || raw.contains(['@', '%', '?', '#', '\\'])
        {
            return Err(Error::Invalid);
        }
        let (scheme, rest) = raw.split_once("://").ok_or(Error::Invalid)?;
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let url = Url::parse(raw).map_err(|_| Error::Invalid)?;
        if !scheme.eq_ignore_ascii_case(url.scheme()) {
            return Err(Error::Invalid);
        }
        let default_port = match url.scheme() {
            "https" => 443,
            "http" => 80,
            _ => return Err(Error::Invalid),
        };
        let canonical = &url[Position::BeforeHost..Position::AfterPort];
        if url.port() == Some(0)
            || !(authority.eq_ignore_ascii_case(canonical)
                || (url.port().is_none()
                    && authority.eq_ignore_ascii_case(&format!("{canonical}:{default_port}"))))
        {
            return Err(Error::Invalid);
        }
        let local = match url.host().ok_or(Error::Invalid)? {
            Host::Ipv4(ip) => ip.is_loopback(),
            Host::Ipv6(ip) => ip.is_loopback(),
            Host::Domain("localhost") => true,
            Host::Domain(name) => {
                if name.len() > 253
                    || name.split('.').any(|label| {
                        label.is_empty()
                            || label.len() > 63
                            || label.starts_with('-')
                            || label.ends_with('-')
                            || !label
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                {
                    return Err(Error::Invalid);
                }
                false
            }
        };
        if !local && url.scheme() != "https" {
            return Err(Error::Invalid);
        }
        let origin = if url.host_str() == Some("localhost") {
            // Never send a local request through name resolution.
            url[..Position::BeforePath].replacen("localhost", "127.0.0.1", 1)
        } else {
            url[..Position::BeforePath].to_owned()
        };
        if path.starts_with('/') || url.path().strip_prefix('/') != Some(path) {
            return Err(Error::Invalid);
        }
        let path = path.strip_suffix('/').unwrap_or(path);
        if let Some(base) = fixed {
            let expected = Url::parse(base).map_err(|_| Error::Invalid)?;
            if origin != expected[..Position::BeforePath]
                || !(path.is_empty()
                    || path == expected.path().trim_start_matches('/')
                    || (self.provider == Provider::Deepseek && path == "v1"))
            {
                return Err(Error::Invalid);
            }
            return Ok((base.to_owned(), local));
        }
        let prefix = if path.is_empty() { "v1" } else { path };
        if !prefix.split('/').all(valid_segment) {
            return Err(Error::Invalid);
        }
        Ok((format!("{origin}/{prefix}"), local))
    }
}

fn valid_segment(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    !segment.is_empty()
        && !segment.starts_with('.')
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
        && !lower.starts_with("sk-")
        && !matches!(
            lower.as_str(),
            "chat"
                | "completions"
                | "messages"
                | "models"
                | "responses"
                | "embeddings"
                | "token"
                | "access_token"
                | "api-key"
                | "api_key"
                | "apikey"
                | "bearer"
        )
}

pub(super) fn valid_model(id: &str, local: bool) -> bool {
    if id.len() > 256
        || !id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._+/:@".contains(&b))
        || id
            .split('/')
            .any(|part| part.is_empty() || part.starts_with('.'))
        || id.contains("..")
        || id.ends_with(':')
        || id.contains(":/")
    {
        return false;
    }
    // Ollama can forward cloud-tagged requests even on its loopback listener.
    if local {
        let lower = id.to_ascii_lowercase();
        if lower.contains(":cloud") || lower.contains("-cloud") {
            return false;
        }
    }
    true
}
