//! Which server to talk to, worked out from what people type.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr};

use ureq::http::Uri;

/// Longest address accepted.
const MAX_ADDRESS: usize = 2048;

/// Why a typed address can't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressProblem {
    Missing,
    Invalid,
    /// Plain `http` to a server outside this PC and the local network.
    NotEncrypted,
}

impl fmt::Display for AddressProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Missing => "Type your endpoint’s address.",
            Self::Invalid => {
                "That address doesn’t look right. It should look like https://api.example.com/v1."
            }
            Self::NotEncrypted => {
                "That address isn’t encrypted, so others could read your key and chat. Use https."
            }
        })
    }
}

/// Base address of an OpenAI-compatible API, such as `https://api.example.com/v1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    base: String,
    private: bool,
}

impl Endpoint {
    /// Accepts addresses with or without a scheme, `/v1`, or a full `/chat/completions` path.
    pub fn parse(typed: &str) -> Result<Self, AddressProblem> {
        let typed = typed.trim();
        if typed.is_empty() {
            return Err(AddressProblem::Missing);
        }
        if typed.len() > MAX_ADDRESS || typed.contains(['#', '?', '\\']) {
            return Err(AddressProblem::Invalid);
        }
        let (scheme, rest) = match typed.split_once("://") {
            Some((scheme, rest)) => (Some(scheme.to_ascii_lowercase()), rest),
            None => (None, typed),
        };
        let uri: Uri = format!("http://{rest}")
            .parse()
            .map_err(|_| AddressProblem::Invalid)?;
        let authority = uri.authority().ok_or(AddressProblem::Invalid)?;
        let host = authority.host();
        if host.is_empty() || authority.as_str().contains('@') {
            return Err(AddressProblem::Invalid);
        }
        let private = is_private(host);
        let scheme = match scheme.as_deref() {
            Some("https") => "https",
            Some("http") | None if private => "http",
            Some("http") => return Err(AddressProblem::NotEncrypted),
            Some(_) => return Err(AddressProblem::Invalid),
            None => "https",
        };
        let mut path = uri.path().trim_end_matches('/');
        for ending in ["/chat/completions", "/models"] {
            path = path.strip_suffix(ending).unwrap_or(path);
        }
        let path = if path.is_empty() { "/v1" } else { path };
        let authority = authority.as_str().to_ascii_lowercase();
        Ok(Self {
            base: format!("{scheme}://{authority}{path}"),
            private,
        })
    }

    /// The address without a trailing slash.
    #[must_use]
    pub fn base(&self) -> &str {
        &self.base
    }

    /// Whether the server is this PC or on the local network.
    #[must_use]
    pub const fn is_private(&self) -> bool {
        self.private
    }

    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}/{path}", self.base)
    }
}

/// Hosts that never leave this PC, the local network, or a private one such as Tailscale.
fn is_private(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => is_private_v4(ip),
        Ok(IpAddr::V6(ip)) => match ip.to_ipv4_mapped() {
            Some(ip) => is_private_v4(ip),
            None => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
        },
        Err(_) => {
            // The last label of a real host name is never a number, so this is an odd IP address.
            let last = host.rsplit('.').next().unwrap_or_default();
            if last.starts_with(|c: char| c.is_ascii_digit()) {
                return false;
            }
            let local = [".localhost", ".local", ".lan", ".internal", ".home.arpa"];
            !host.contains('.')
                || host.ends_with(".ts.net")
                || local.iter().any(|ending| host.ends_with(ending))
        }
    }
}

const fn is_private_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || (a == 100 && b & 0xC0 == 64)
}

/// A tab's address without anything that could hold a private code, or `None` if it is not a web
/// page.
pub(crate) fn bare_address(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = authority.rsplit('@').next().unwrap_or_default();
    Some(format!("{scheme}://{host}{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(typed: &str) -> Result<String, AddressProblem> {
        Endpoint::parse(typed).map(|endpoint| endpoint.base)
    }

    #[test]
    fn typed_addresses_become_one_form() {
        for (typed, expected) in [
            ("https://api.example.com/v1", "https://api.example.com/v1"),
            ("  API.Example.com ", "https://api.example.com/v1"),
            (
                "https://api.example.com/v1/chat/completions",
                "https://api.example.com/v1",
            ),
            (
                "https://api.example.com/v1/models/",
                "https://api.example.com/v1",
            ),
            (
                "https://gateway.example/api/v1/",
                "https://gateway.example/api/v1",
            ),
            ("localhost:11434", "http://localhost:11434/v1"),
            ("http://192.168.1.20:8000/v1", "http://192.168.1.20:8000/v1"),
            ("http://[::1]:8000", "http://[::1]:8000/v1"),
            ("http://gpu-box:8000", "http://gpu-box:8000/v1"),
            ("http://box.tail1.ts.net", "http://box.tail1.ts.net/v1"),
        ] {
            assert_eq!(base(typed).as_deref(), Ok(expected), "{typed}");
        }
    }

    #[test]
    fn unusable_addresses_are_refused() {
        for typed in [
            "https://user:pass@example.com/v1",
            "https://example.com/v1?key=1",
            "https://example.com/#x",
            "ftp://example.com",
            "https://",
            "two words",
        ] {
            assert_eq!(base(typed), Err(AddressProblem::Invalid), "{typed}");
        }
        assert_eq!(base("  "), Err(AddressProblem::Missing));
        for typed in [
            "http://api.example.com/v1",
            "http://8.8.8.8",
            "http://127.0.0.1.example.com",
            "http://localhost.example.com",
            "http://134744072",
            "http://100.200.0.1",
        ] {
            assert_eq!(base(typed), Err(AddressProblem::NotEncrypted), "{typed}");
        }
    }

    #[test]
    fn tab_addresses_lose_private_parts() {
        let bare = |url| bare_address(url);
        assert_eq!(
            bare("https://me:pw@a.example/x/y?token=1#z").as_deref(),
            Some("https://a.example/x/y")
        );
        assert_eq!(
            bare("https://a.example?t=1").as_deref(),
            Some("https://a.example")
        );
        assert_eq!(bare("about:newtab"), None);
        assert_eq!(bare("file:///C:/Users/me/taxes.pdf"), None);
    }
}
