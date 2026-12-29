//! Privacy policy applied before browser-initiated navigations reach the network.

use std::borrow::Cow;

/// Remove known tracking parameters, retaining other query bytes, order and fragments.
/// Signed URLs are left intact because even an innocuous change can invalidate them.
#[must_use]
pub fn clean_navigation_url(raw: &str) -> Cow<'_, str> {
    let Ok(parsed) = url::Url::parse(raw) else {
        return Cow::Borrowed(raw);
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return Cow::Borrowed(raw);
    }
    let (before_fragment, fragment) = raw
        .split_once('#')
        .map_or((raw, None), |(url, fragment)| (url, Some(fragment)));
    let Some((base, query)) = before_fragment.split_once('?') else {
        return Cow::Borrowed(raw);
    };
    let parameter_name = |part: &str| {
        url::form_urlencoded::parse(part.as_bytes())
            .next()
            .map(|(key, _)| key.to_ascii_lowercase())
            .unwrap_or_default()
    };
    if query.split('&').any(|part| {
        matches!(
            parameter_name(part).as_str(),
            "signature" | "sig" | "x-amz-signature" | "x-goog-signature"
        )
    }) {
        return Cow::Borrowed(raw);
    }
    let kept: Vec<&str> = query
        .split('&')
        .filter(|part| {
            !matches!(
                parameter_name(part).as_str(),
                "utm_source"
                    | "utm_medium"
                    | "utm_campaign"
                    | "utm_term"
                    | "utm_content"
                    | "utm_id"
                    | "fbclid"
                    | "gclid"
                    | "dclid"
                    | "msclkid"
                    | "mc_cid"
                    | "mc_eid"
            )
        })
        .collect();
    let cleaned = kept.join("&");
    if cleaned == query {
        return Cow::Borrowed(raw);
    }
    let mut result = base.to_string();
    if !kept.is_empty() {
        result.push('?');
        result.push_str(&cleaned);
    }
    if let Some(fragment) = fragment {
        result.push('#');
        result.push_str(fragment);
    }
    Cow::Owned(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_encoded_identifiers_and_keeps_fragments_and_unknown_parameters() {
        for (input, expected) in [
            (
                "https://e.test/?%75tm_source=x&UTM_MEDIUM=y#part",
                "https://e.test/#part",
            ),
            (
                "https://e.test/?id=1&fbclid=x&id=2&x=%2f&empty=",
                "https://e.test/?id=1&id=2&x=%2f&empty=",
            ),
            (
                "https://e.test/?utm_custom=keep&ref=friend",
                "https://e.test/?utm_custom=keep&ref=friend",
            ),
            (
                "https://e.test/#?utm_source=keep",
                "https://e.test/#?utm_source=keep",
            ),
            (
                "file:///tmp/page?utm_source=keep",
                "file:///tmp/page?utm_source=keep",
            ),
            ("not a URL?utm_source=keep", "not a URL?utm_source=keep"),
        ] {
            assert_eq!(clean_navigation_url(input), expected);
            assert_eq!(clean_navigation_url(expected), expected);
        }
    }
}
