//! Which site an address belongs to, and which sites a person named.

use std::fmt;

use url::{Host, Url};

/// The longest host name there can be.
const MAX_HOST: usize = 253;

/// Endings of common file names that are also endings of sites.
const FILE_ENDINGS: [&str; 31] = [
    "one",
    "dot",
    "ai",
    "app",
    "as",
    "bz",
    "cab",
    "cat",
    "cc",
    "cfd",
    "la",
    "mk",
    "ml",
    "mm",
    "mov",
    "pl",
    "pm",
    "properties",
    "ps",
    "pub",
    "py",
    "rs",
    "sc",
    "sh",
    "so",
    "st",
    "tf",
    "tm",
    "vi",
    "zip",
    "md",
];

/// Endings of sites that are also common words in code, as in `window.open`. A path makes clear that
/// a site is meant.
const CODE_ENDINGS: [&str; 45] = [
    "at", "bar", "box", "call", "channel", "click", "data", "date", "day", "dev", "do", "email",
    "events", "foo", "group", "host", "id", "in", "info", "io", "is", "it", "link", "live", "map",
    "me", "my", "name", "new", "now", "open", "page", "parts", "phone", "play", "post", "read",
    "run", "search", "select", "show", "style", "target", "to", "top",
];

/// Everything under one registered name: `mail.example.com` and `example.com` are the same site.
///
/// Where nobody can say who owns what (addresses in numbers, `localhost`, names without a public
/// ending), it is the exact host and port. International names stay in their coded form, `xn--…`,
/// so that a look-alike can't pass for the real one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Site(String);

impl fmt::Display for Site {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The site of an address, or `None` if it isn't one that agents may open.
#[must_use]
pub fn site(url: &str) -> Option<Site> {
    let url = web(url)?;
    if let Host::Domain(name) = url.host()? {
        let name = name.strip_suffix('.').unwrap_or(name);
        if name.len() > MAX_HOST || name.split('.').any(str::is_empty) {
            return None;
        }
        if let Some(domain) = registered(name) {
            return Some(Site(domain.to_string()));
        }
        // An ending under which others have their sites, such as `github.io`, can be one itself.
        if is_public(name) {
            return Some(Site(name.to_string()));
        }
        return Some(Site(format!("{name}:{}", url.port_or_known_default()?)));
    }
    let host = url.host_str()?;
    Some(Site(format!("{host}:{}", url.port_or_known_default()?)))
}

/// An address that agents may open: `http` or `https`, and without a user name, which is there to
/// mislead.
pub(crate) fn web(url: &str) -> Option<Url> {
    let url = Url::parse(url).ok()?;
    let is_web = matches!(url.scheme(), "http" | "https");
    (is_web && url.has_host() && url.username().is_empty() && url.password().is_none())
        .then_some(url)
}

/// The part of a name that one owner registered, if it has a public ending.
fn registered(name: &str) -> Option<&str> {
    let domain = psl::domain(name.as_bytes())?;
    if !domain.suffix().is_known() {
        return None;
    }
    std::str::from_utf8(domain.as_bytes()).ok()
}

/// Whether a name is itself a public ending.
fn is_public(name: &str) -> bool {
    psl::suffix(name.as_bytes())
        .is_some_and(|suffix| suffix.is_known() && suffix.as_bytes() == name.as_bytes())
}

/// The sites whose addresses are written in a request. Where it isn't clear that something is an
/// address, it is left out, and Blitz asks when an agent goes there.
#[must_use]
pub fn named_in(request: &str) -> Vec<Site> {
    let mut sites = Vec::new();
    let mut after_at = false;
    for word in request.split_whitespace() {
        let whole = scheme_of(word.trim_start_matches(OPENING)).is_some();
        // An address can hold commas. Only its beginning counts then.
        let parts: Vec<&str> = if whole {
            vec![word]
        } else {
            word.split([',', ';']).collect()
        };
        for part in parts {
            if !after_at
                && let Some(site) = written(part)
                && !sites.contains(&site)
            {
                sites.push(site);
            }
            after_at = part.ends_with('@');
        }
    }
    sites
}

/// What can stand around an address in a sentence.
const OPENING: [char; 14] = [
    '(', '[', '{', '<', '"', '\'', '`', '“', '‘', '„', '«', '*', '_', '¿',
];
const CLOSING: [char; 23] = [
    ')', ']', '}', '>', '"', '\'', '`', '”', '’', '“', '»', '*', '_', '.', ',', ';', ':', '!', '?',
    '…', '。', '，', '、',
];

/// The rest of an address after `http://` or `https://`.
fn scheme_of(word: &str) -> Option<&str> {
    ["https://", "http://"].iter().find_map(|scheme| {
        let start = word.get(..scheme.len())?;
        start
            .eq_ignore_ascii_case(scheme)
            .then(|| &word[scheme.len()..])
    })
}

/// The site of a word that is an address.
fn written(word: &str) -> Option<Site> {
    let word = word.trim_start_matches(OPENING).trim_end_matches(CLOSING);
    let word = word
        .strip_suffix("’s")
        .or(word.strip_suffix("'s"))
        .unwrap_or(word);
    let whole = scheme_of(word);
    let host = whole.unwrap_or(word).split(['/', '?', '#']).next()?;
    // Anything else, such as an e-mail address or a path, is not clearly one host.
    if !host
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
    {
        return None;
    }
    if whole.is_some() {
        return site(word);
    }
    is_clearly_host(host, word.len() > host.len()).then(|| site(&format!("http://{word}")))?
}

/// Whether someone who writes this without `https://` means a site.
fn is_clearly_host(host: &str, has_path: bool) -> bool {
    // In languages without spaces, the words around an address would be part of it.
    if !host.is_ascii() {
        return false;
    }
    if let Some((name, _)) = host.split_once(':')
        && (name == "localhost" || name.parse::<std::net::Ipv4Addr>().is_ok())
    {
        return true;
    }
    let name = host.split(':').next().unwrap_or_default();
    let lower = name.to_ascii_lowercase();
    let Some(domain) = registered(&lower) else {
        return false;
    };
    let Some((owner, ending)) = domain.split_once('.') else {
        return false;
    };
    // "It broke.Is it fixed?" has a capital only after the dot.
    let last = name.rsplit('.').next().unwrap_or_default();
    let is_sentence = last.starts_with(|c: char| c.is_ascii_uppercase())
        && last.chars().any(|c| c.is_ascii_lowercase());
    // "at 9.am"
    let is_number = owner.chars().all(|c| c.is_ascii_digit());
    let is_ambiguous =
        FILE_ENDINGS.contains(&ending) || (CODE_ENDINGS.contains(&ending) && !has_path);
    !is_sentence && !is_number && (!is_ambiguous || lower.starts_with("www."))
}

/// An address without what can be private: the query, the fragment and any user name. Addresses
/// that hold their content, such as `data:`, keep only their kind.
#[must_use]
pub fn bare(url: &str) -> String {
    let start = url.split(['?', '#']).next().unwrap_or_default();
    let Ok(mut parsed) = Url::parse(url) else {
        return start.to_string();
    };
    if matches!(parsed.scheme(), "data" | "javascript" | "blob") {
        return format!("{}:", parsed.scheme());
    }
    parsed.set_query(None);
    parsed.set_fragment(None);
    // These fail only for addresses that can't have them.
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    parsed.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(url: &str) -> Option<String> {
        site(url).map(|site| site.to_string())
    }

    fn named(request: &str) -> Vec<String> {
        named_in(request).iter().map(Site::to_string).collect()
    }

    #[test]
    fn a_site_is_what_one_owner_registered() {
        assert_eq!(
            site("https://mail.example.com/a"),
            site("http://example.com")
        );
        assert_eq!(name("https://www.bbc.co.uk").as_deref(), Some("bbc.co.uk"));
        for (one, other) in [
            ("https://a.github.io", "https://b.github.io"),
            ("https://github.io", "https://a.github.io"),
            ("https://example.co.uk", "https://other.co.uk"),
            ("http://localhost:1", "http://localhost:2"),
            ("http://localhost", "https://localhost"),
            ("http://a.localhost:1", "http://b.localhost:1"),
            ("http://10.0.0.1", "http://10.0.0.2"),
            ("http://10.0.0.1", "http://10.0.0.1:8080"),
            ("http://[::1]:1", "http://[::1]:2"),
            // Nobody knows who owns what under these.
            ("http://a.corp.internal", "http://b.corp.internal"),
            ("http://router", "http://router:8080"),
        ] {
            assert!(
                site(one).is_some() && site(other).is_some(),
                "{one} {other}"
            );
            assert_ne!(site(one), site(other), "{one} {other}");
        }
    }

    #[test]
    fn a_site_reads_the_same_however_it_is_written() {
        for same in [
            "HTTPS://EXAMPLE.COM",
            "https://example.com./",
            "https://example.com:8443/x",
            "https://ｅxample。com",
            "https:\\\\example.com\\x",
            " https://exa\nmple.com",
        ] {
            assert_eq!(name(same).as_deref(), Some("example.com"), "{same}");
        }
        for loopback in ["http://127.0.0.1", "http://2130706433", "http://0x7f.1"] {
            assert_eq!(name(loopback).as_deref(), Some("127.0.0.1:80"));
        }
        assert_eq!(name("https://[0:0::1]").as_deref(), Some("[::1]:443"));
    }

    #[test]
    fn a_look_alike_can_not_pass_for_the_real_one() {
        // The first letter is Cyrillic.
        assert_eq!(
            name("https://\u{430}pple.com").as_deref(),
            Some("xn--pple-43d.com")
        );
        assert_eq!(
            name("https://www.食狮.公司.cn").as_deref(),
            Some("xn--85x722f.xn--55qx5d.cn")
        );
    }

    #[test]
    fn other_addresses_have_no_site() {
        for url in [
            "javascript:alert(1)",
            "file:///C:/a.txt",
            "https://bank.com@evil.com",
            "https://bank.com:x@evil.com",
            "https://:x@evil.com",
            "data:text/html,x",
            "blob:https://example.com/1",
            "about:blank",
            "mailto:a@example.com",
            "ftp://example.com",
            "example.com",
            "//example.com",
            "https://",
            "https://a..com",
            "https://exa mple.com",
            "",
        ] {
            assert_eq!(site(url), None, "{url}");
        }
        assert_eq!(site(&format!("https://{}com", "a.".repeat(200))), None);
    }

    #[test]
    fn sites_the_person_wrote_are_found() {
        assert_eq!(
            named("compare example.com and https://www.bbc.co.uk/news."),
            ["example.com", "bbc.co.uk"]
        );
        for (request, sites) in [
            (
                "(see Example.COM, “shop.example.org”!)",
                &["example.com", "example.org"][..],
            ),
            ("example.com/a and www.example.com", &["example.com"]),
            ("example.com’s prices", &["example.com"]),
            ("medium.com/@someone", &["medium.com"]),
            ("a.com,b.com;c.com", &["a.com", "b.com", "c.com"]),
            (
                "http://localhost:3000/x and localhost:4000",
                &["localhost:3000", "localhost:4000"],
            ),
            ("http://10.0.0.1", &["10.0.0.1:80"]),
            (
                "https://claude.ai or www.allegro.pl",
                &["claude.ai", "allegro.pl"],
            ),
            ("http://intranet/list", &["intranet:80"]),
            (
                "www.jo.name jo.page/a https://jo.email",
                &["jo.name", "jo.page", "jo.email"],
            ),
            ("amazon.co.in", &["amazon.co.in"]),
        ] {
            assert_eq!(named(request), sites, "{request}");
        }
    }

    #[test]
    fn nothing_else_the_person_wrote_is_a_site() {
        for request in [
            "open notes.txt, README.md, run.sh, main.rs, photos.zip, logo.ai",
            "write to ann@example.com or mailto:ann@example.com",
            "ann @ example.com, @example.com, #example.com",
            "e.g. this, i.e. that, the U.S. at 9.am, v1.2.3 on 1.2.3.4",
            "It broke.Is it fixed? Ask Acme Co.Ltd",
            "https://bank.com@evil.com https://bank.com\\@evil.com ann:pw@evil.com",
            "ftp://example.com file:///example.com C:\\example.com ./example.com ~/example.com",
            "/srv/example.com docs/example.com",
            "https://a..com .co.uk github.io example.com-like a=example.com",
            "打开example.com看看",
            "localhost",
            "window.open user.email this.id obj.name file.name config.in array.map note.page pandas.read",
            "plus.one and polka.dot",
            "",
        ] {
            assert_eq!(named(request), [""; 0], "{request}");
        }
        // Only the site itself, not what its address mentions.
        assert_eq!(
            named("https://a.com/?to=https://evil.com,evil.org"),
            ["a.com"]
        );
    }

    #[test]
    fn a_bare_address_has_no_private_part() {
        for (url, bared) in [
            ("https://a.com/x?t=1#y", "https://a.com/x"),
            ("https://a.com/x#y?t", "https://a.com/x"),
            ("https://ann:pw@a.com/x", "https://a.com/x"),
            ("mailto:ann@a.com?body=secret", "mailto:ann@a.com"),
            ("data:text/html,secret", "data:"),
            ("javascript:secret()", "javascript:"),
            ("blob:https://a.com/secret", "blob:"),
            ("/x?t=1", "/x"),
            ("", ""),
        ] {
            assert_eq!(bare(url), bared);
        }
    }
}
