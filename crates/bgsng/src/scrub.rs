//! Credentials recognised by their shape inside text, whatever field holds them: event
//! metadata and messages are written by apps, so a secret there can have any name.
//! Only shapes that are credentials by construction are matched, never "random-looking"
//! strings, which would also hide error ids, commit SHAs and fingerprints.

use crate::render::{REDACTED, is_secret_name};

/// Token prefixes, and the fewest characters that must follow for the rest to count as
/// the secret. The prefix stays visible, so the kind of credential is still known.
const PREFIXES: &[(&str, usize)] = &[
    ("xoxb-", 10),
    ("xoxp-", 10),
    ("xoxa-", 10),
    ("xoxr-", 10),
    ("xoxs-", 10),
    ("xoxe-", 10),
    ("xapp-", 10),
    ("ghp_", 20),
    ("gho_", 20),
    ("ghu_", 20),
    ("ghs_", 20),
    ("ghr_", 20),
    ("github_pat_", 20),
    ("glpat-", 16),
    ("sk_live_", 12),
    ("rk_live_", 12),
    ("sk_test_", 12),
    ("rk_test_", 12),
    ("whsec_", 16),
    ("sk-ant-", 20),
    ("sk-proj-", 20),
    ("AKIA", 16),
    ("ASIA", 16),
    ("AIza", 30),
    ("npm_", 30),
    ("shpat_", 20),
    ("shpss_", 20),
    ("SG.", 20),
];

/// Webhook addresses whose path is the credential, matched from the host on.
const WEBHOOK_PREFIXES: &[&str] = &[
    "hooks.slack.com/services/",
    "hooks.slack.com/workflows/",
    "hooks.slack.com/triggers/",
    "discord.com/api/webhooks/",
    "discordapp.com/api/webhooks/",
    "outlook.office.com/webhook/",
    "hooks.zapier.com/hooks/catch/",
];

/// Query and fragment parameters that carry a credential, besides any name
/// `is_secret_name` already matches (`access_token`, `X-Amz-Signature`, `api_key`).
const URL_SECRET_PARAMS: &[&str] = &["key", "sig", "pass", "pwd"];

/// `text` with every credential it holds replaced by `[redacted]`, or `None` when it
/// holds none.
pub fn scrub(text: &str) -> Option<String> {
    let mut found = Vec::new();
    prefixed_tokens(text, &mut found);
    jwts(text, &mut found);
    auth_schemes(text, &mut found);
    private_keys(text, &mut found);
    urls(text, &mut found);
    if found.is_empty() {
        return None;
    }
    found.sort_unstable();
    let mut out = String::with_capacity(text.len());
    // `at` is where the text still to copy starts: after the first range, the end of
    // the last one, so a range that overlaps or touches it only extends it.
    let mut at = 0;
    for (i, (start, end)) in found.into_iter().enumerate() {
        if i > 0 && start <= at {
            at = at.max(end);
            continue;
        }
        out.push_str(&text[at..start]);
        out.push_str(REDACTED);
        at = end;
    }
    out.push_str(&text[at..]);
    Some(out)
}

fn word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// True when nothing word-like comes right before `at`, so a match starts a word.
fn starts_word(s: &str, at: usize) -> bool {
    at == 0 || !word_char(s.as_bytes()[at - 1])
}

/// The last stretch of token characters scanned. A marker repeated inside one stretch
/// reuses its end instead of scanning the rest again, which hostile text could use to
/// make scrubbing take quadratic time.
#[derive(Default)]
struct Run {
    start: usize,
    end: usize,
    /// `end` without trailing dots.
    trimmed: usize,
}

impl Run {
    /// Where a token from `from` ends: letters, digits, `_`, `-` and `extra`, without a
    /// trailing `.` (the end of a sentence, not of the token). Pass the same `extra` on
    /// every call with one `Run`.
    fn end(&mut self, s: &str, from: usize, extra: &[u8]) -> usize {
        if !(self.start <= from && from < self.end) {
            let b = s.as_bytes();
            let mut end = from;
            while end < b.len() && (word_char(b[end]) || b[end] == b'-' || extra.contains(&b[end]))
            {
                end += 1;
            }
            let mut trimmed = end;
            while trimmed > from && b[trimmed - 1] == b'.' {
                trimmed -= 1;
            }
            *self = Run {
                start: from,
                end,
                trimmed,
            };
        }
        self.trimmed.max(from)
    }
}

fn prefixed_tokens(s: &str, found: &mut Vec<(usize, usize)>) {
    let mut run = Run::default();
    for (prefix, min) in PREFIXES {
        for (at, _) in s.match_indices(prefix) {
            let from = at + prefix.len();
            let end = run.end(s, from, b".");
            if starts_word(s, at) && end - from >= *min {
                found.push((from, end));
            }
        }
    }
}

fn jwts(s: &str, found: &mut Vec<(usize, usize)>) {
    let mut run = Run::default();
    // The dots in the run that starts at `dots_of`, looked up instead of counted again.
    let (mut dots, mut dots_of) = (Vec::new(), None);
    for (at, _) in s.match_indices("eyJ") {
        if !starts_word(s, at) {
            continue;
        }
        let end = run.end(s, at, b".");
        if dots_of != Some(run.start) {
            dots_of = Some(run.start);
            dots = s.as_bytes()[run.start..run.end]
                .iter()
                .enumerate()
                .filter(|(_, c)| **c == b'.')
                .map(|(i, _)| run.start + i)
                .collect();
        }
        let inside = &dots[dots.partition_point(|&d| d < at)..dots.partition_point(|&d| d < end)];
        if let [first, second] = *inside
            && first - at >= 4
            && second - first > 4
            && end - second > 4
            && s[first + 1..].starts_with("eyJ")
        {
            found.push((at, end));
        }
    }
}

/// Credentials have digits, padding or mixed case; words in a sentence don't, so
/// "basic authentication" stays while "Basic dXNlcjpwYXNz" goes.
fn looks_random(tok: &str) -> bool {
    let has = |f: fn(&char) -> bool| tok.chars().any(|c| f(&c));
    has(char::is_ascii_digit)
        || tok.contains(['=', '+', '/'])
        || (has(char::is_ascii_uppercase) && has(char::is_ascii_lowercase))
}

fn auth_schemes(s: &str, found: &mut Vec<(usize, usize)>) {
    let lower = s.to_ascii_lowercase();
    let mut run = Run::default();
    for scheme in ["bearer ", "basic "] {
        for (at, _) in lower.match_indices(scheme) {
            let mut from = at + scheme.len();
            while s.as_bytes().get(from) == Some(&b' ') {
                from += 1;
            }
            let end = run.end(s, from, b"._~+/=");
            if starts_word(s, at) && end - from >= 8 && looks_random(&s[from..end]) {
                found.push((from, end));
            }
        }
    }
}

fn private_keys(s: &str, found: &mut Vec<(usize, usize)>) {
    const BEGIN: &str = "-----BEGIN ";
    let ends: Vec<usize> = s.match_indices("-----END").map(|(at, _)| at).collect();
    for (at, _) in s.match_indices(BEGIN) {
        let label_from = at + BEGIN.len();
        let Some(label_len) = s[label_from..].find("-----") else {
            continue;
        };
        if !s[label_from..label_from + label_len].contains("PRIVATE KEY") {
            continue;
        }
        let body = label_from + label_len + "-----".len();
        let end = ends
            .get(ends.partition_point(|&e| e < body))
            .copied()
            .unwrap_or(s.len());
        if end > body {
            found.push((body, end));
        }
    }
}

/// Characters that end a URL in running text.
fn ends_url(c: u8) -> bool {
    c.is_ascii_whitespace() || b"\"'<>`".contains(&c)
}

fn urls(s: &str, found: &mut Vec<(usize, usize)>) {
    let b = s.as_bytes();
    let mut from = 0;
    while from < b.len() {
        let to = b[from..]
            .iter()
            .position(|c| ends_url(*c))
            .map_or(b.len(), |p| from + p);
        urls_in_stretch(s, from, to, found);
        from = to + 1;
    }
}

/// The URLs in one stretch of text without whitespace or quotes, which all end where
/// it ends. Each part of the stretch is read once, however many URLs it holds: a
/// password in a URL's userinfo, the path of a known webhook address, and secret query
/// or fragment parameters.
fn urls_in_stretch(s: &str, from: usize, to: usize, found: &mut Vec<(usize, usize)>) {
    let b = s.as_bytes();
    let mut end = to;
    while end > from && b".,;:)!?".contains(&b[end - 1]) {
        end -= 1;
    }
    let first = |from: usize, to: usize, set: &[u8]| {
        b[from..to]
            .iter()
            .position(|c| set.contains(c))
            .map_or(to, |p| from + p)
    };
    // The next `?` or `#` at or after the authority of the URL before, so each search
    // starts where the last one stopped.
    let mut query = from;
    let mut params_from = None;
    for (i, _) in s[from..end].match_indices("://") {
        let sep = from + i;
        let mut start = sep;
        while start > from
            && (b[start - 1].is_ascii_alphanumeric() || b"+.-".contains(&b[start - 1]))
        {
            start -= 1;
        }
        let rest = sep + 3;
        if start == sep || !b[start].is_ascii_alphabetic() || rest >= end {
            continue;
        }
        let authority_end = first(rest, end, b"/?#");
        let authority = &s[rest..authority_end];
        let mut host = rest;
        if let Some(at) = authority.rfind('@') {
            host = rest + at + 1;
            if let Some(colon) = authority[..at].find(':')
                && colon + 1 < at
            {
                found.push((rest + colon + 1, rest + at));
            }
        }
        if query < authority_end {
            query = first(authority_end, end, b"?#");
        }
        let path_end = query;
        if let Some(prefix) = WEBHOOK_PREFIXES.iter().find(|p| {
            b[host..path_end].len() >= p.len()
                && b[host..host + p.len()].eq_ignore_ascii_case(p.as_bytes())
        }) {
            if path_end > host + prefix.len() {
                found.push((host + prefix.len(), path_end));
            }
        } else if s[host..authority_end]
            .split(':')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .ends_with(".webhook.office.com")
            && path_end > authority_end + 1
        {
            found.push((authority_end + 1, path_end));
        }
        if params_from.is_none() && path_end < end {
            params_from = Some(path_end);
        }
    }
    if let Some(params) = params_from {
        secret_params(s, params, end, found);
    }
}

/// Secret parameters from the `?` or `#` at `from` to `end`, read once for every URL in
/// the stretch. A name follows any of `?`, `#`, `&` or `;`, so a URL nested in another's
/// parameter has its own first parameter read too; a secret value runs to the next `&`,
/// `;` or `#`, so a `?` inside one does not cut it short.
fn secret_params(s: &str, from: usize, end: usize, found: &mut Vec<(usize, usize)>) {
    let b = s.as_bytes();
    // The next `&`, `;` or `#` at or after the last secret value, kept between values.
    let mut value_end = from;
    let mut seg = from + 1;
    while seg < end {
        let seg_end = b[seg..end]
            .iter()
            .position(|c| b"?#&;".contains(c))
            .map_or(end, |p| seg + p);
        if let Some(eq) = s[seg..seg_end].find('=') {
            let name = s[seg..seg + eq].to_ascii_lowercase();
            let value = seg + eq + 1;
            if value < seg_end
                && (is_secret_name(&name) || URL_SECRET_PARAMS.contains(&name.as_str()))
            {
                if value_end < value {
                    value_end = b[value..end]
                        .iter()
                        .position(|c| b"#&;".contains(c))
                        .map_or(end, |p| value + p);
                }
                found.push((value, value_end));
            }
        }
        seg = seg_end + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_input_never_panics() {
        for text in [
            "",
            "://",
            "a://",
            "x://@",
            "https://:@",
            "https://u:@h",
            "https://h/?#&=",
            "https://h?key=",
            "https://h#",
            "Bearer ",
            "basic",
            "-----BEGIN ",
            concat!("-----BEGIN PRIVATE", " KEY-----"),
            "eyJ",
            "eyJ..",
            "AKIA",
            "ghp_",
            "ü://ä?key=ö&sig=ß",
            "héllo https://hooks.slack.com/services/ö/é ünd",
            "Bearer ééééééééé",
            "xoxb-ééééééééééé",
            concat!("https://ü:", "ö@ä/"),
        ] {
            let _ = scrub(text);
        }
        assert_eq!(
            scrub(concat!("https://ü:", "ö@ä/")).as_deref(),
            Some("https://ü:[redacted]@ä/")
        );
    }

    #[test]
    fn touching_credentials_come_out_as_one() {
        assert_eq!(
            scrub("https://h/?key=AIzaSyA1234567890abcdefghijklmnopqrstu").as_deref(),
            Some("https://h/?key=[redacted]")
        );
    }

    #[test]
    fn hostile_text_is_scrubbed_in_linear_time() {
        // Event text is written by whoever uses the app, so a field can repeat a marker
        // until every scan from it runs to the end of the text.
        let header = concat!("-----BEGIN PRIVATE", " KEY-----");
        for unit in [
            "a://",
            "a://h/?k=",
            "x://u:p@",
            "-AKIA",
            "-eyJ",
            "eyJ.",
            "bearer ",
            "-----BEGIN ",
            header,
        ] {
            let text = unit.repeat(200_000 / unit.len());
            let started = std::time::Instant::now();
            let _ = scrub(&text);
            let took = started.elapsed();
            assert!(
                took < std::time::Duration::from_millis(500),
                "{unit:?} took {took:?}"
            );
        }
    }

    #[test]
    fn url_parameters_are_read_once_but_nested_urls_keep_theirs() {
        for (text, want) in [
            (
                "https://a.test/login?next=https://b.test/cb?token=abc1&x=1",
                "https://a.test/login?next=https://b.test/cb?token=[redacted]&x=1",
            ),
            (
                "https://h.test/?token=ab?cd&x=1",
                "https://h.test/?token=[redacted]&x=1",
            ),
            (
                "https://h.test/?a=1&key=k1 and https://g.test/#sig=s2;b=2",
                "https://h.test/?a=1&key=[redacted] and https://g.test/#sig=[redacted];b=2",
            ),
        ] {
            assert_eq!(scrub(text).as_deref(), Some(want), "{text}");
        }
    }
}
