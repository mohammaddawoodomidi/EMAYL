//! Opt-in "tell me when this message is opened".
//!
//! How it works, and what it is not:
//!
//! * The sender switches it on **for one message**. The message then carries a visible
//!   sentence saying so, and a tiny picture whose address is unique to that message.
//! * When a recipient's mail program loads the picture, the sender's own small web service
//!   (the "relay", see `relay/` in the project) notes that the address was fetched. EMAYL asks
//!   the relay for those notes now and then.
//! * It does nothing about, and makes no attempt to get around, mail programs and providers that
//!   block or pre-load pictures. Where pictures are blocked nothing is reported; where a provider
//!   loads them for the recipient (Apple Mail privacy protection, some web mail) an "open" can
//!   be reported although nobody looked. So the result is a hint, never proof.
//! * The relay learns nothing about the recipient except that the address was fetched, when, and
//!   whether the fetch looks automatic. It does not keep an internet address or a location.
//!
//! The picture's address is `https://<relay>/o/<token>.gif`. A token is 16 random bytes plus a
//! 16 byte signature made with a secret that only this program and the relay know, so the relay
//! ignores addresses nobody here made (nobody can fill it with invented "opens") and one message's
//! token says nothing about another's.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use hmac::{Hmac, Mac};
use serde::Deserialize;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::oauth::HttpTransport;

/// Most tokens asked about in one request.
pub const MAX_TOKENS_PER_ASK: usize = 40;
/// Length of a finished token in characters (32 bytes, URL-safe base64 without padding).
pub const TOKEN_CHARS: usize = 43;
/// How long a message is followed: after this many seconds it is no longer asked about.
pub const FOLLOW_SECS: i64 = 30 * 24 * 3600;

/// The sentence every tracked message carries, in plain view.
pub const NOTICE: &str = "This message includes a small image that tells the sender when it is opened. \
Blocking images in your mail program stops that.";

type HmacSha256 = Hmac<Sha256>;

/// The sender's own web service plus the secret shared with it.
#[derive(Clone)]
pub struct Relay {
    base: String,
    secret: Zeroizing<[u8; 32]>,
}

impl std::fmt::Debug for Relay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Relay")
            .field("base", &self.base)
            .field("secret", &"<redacted>")
            .finish()
    }
}

/// Checks and tidies the address of the relay: `https` only, a host name, nothing else
/// (no sign-in part, no path, no query). Returns it without a trailing slash.
pub fn parse_base(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() || t.len() > 200 || t.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let u = url::Url::parse(t).ok()?;
    if u.scheme() != "https"
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
        || !(u.path().is_empty() || u.path() == "/")
        || u.port().is_some_and(|p| p == 0)
    {
        return None;
    }
    let host = u.host_str()?;
    // A bare name such as "localhost" or an address that only works on one computer is useless
    // to a recipient.
    if !host.contains('.') || host.ends_with('.') {
        return None;
    }
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
        let private = match ip {
            std::net::IpAddr::V4(v) => {
                v.is_private() || v.is_loopback() || v.is_link_local() || v.is_unspecified()
            }
            std::net::IpAddr::V6(v) => v.is_loopback() || v.is_unspecified(),
        };
        if private {
            return None;
        }
    }
    let mut base = format!("https://{host}");
    if let Some(p) = u.port() {
        base.push_str(&format!(":{p}"));
    }
    Some(base)
}

/// A fresh random secret (shown to the person once so they can give it to their relay).
pub fn new_secret() -> Option<Zeroizing<[u8; 32]>> {
    let mut s = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut s[..]).ok()?;
    Some(s)
}

/// The secret as text for copying into the relay's settings.
pub fn secret_text(secret: &[u8; 32]) -> String {
    B64.encode(secret)
}

/// Reads a secret written by [`secret_text`].
pub fn parse_secret(text: &str) -> Option<Zeroizing<[u8; 32]>> {
    let bytes = Zeroizing::new(B64.decode(text.trim()).ok()?);
    let mut s = Zeroizing::new([0u8; 32]);
    (bytes.len() == 32).then(|| {
        s.copy_from_slice(&bytes);
        s
    })
}

impl Relay {
    pub fn new(base: &str, secret: Zeroizing<[u8; 32]>) -> Option<Self> {
        Some(Self {
            base: parse_base(base)?,
            secret,
        })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    fn mac(&self, data: &[u8]) -> Option<[u8; 32]> {
        let mut m = <HmacSha256 as hmac::KeyInit>::new_from_slice(&self.secret[..]).ok()?;
        m.update(data);
        Some(m.finalize().into_bytes().into())
    }

    /// A new token for one message.
    pub fn new_token(&self) -> Option<String> {
        let mut id = [0u8; 16];
        getrandom::fill(&mut id).ok()?;
        self.token_for(&id)
    }

    fn signed_id(id: &[u8]) -> Vec<u8> {
        let mut data = b"open:".to_vec();
        data.extend_from_slice(id);
        data
    }

    fn token_for(&self, id: &[u8; 16]) -> Option<String> {
        let tag = self.mac(&Self::signed_id(id))?;
        let mut raw = Vec::with_capacity(32);
        raw.extend_from_slice(id);
        raw.extend_from_slice(&tag[..16]);
        Some(B64.encode(raw))
    }

    /// True when the token was made with this relay's secret.
    pub fn token_is_ours(&self, token: &str) -> bool {
        let Ok(raw) = B64.decode(token) else {
            return false;
        };
        if token.len() != TOKEN_CHARS || raw.len() != 32 {
            return false;
        }
        let Some(tag) = self.mac(&Self::signed_id(&raw[..16])) else {
            return false;
        };
        // Compared without stopping at the first difference.
        tag[..16]
            .iter()
            .zip(&raw[16..])
            .fold(0u8, |d, (a, b)| d | (a ^ b))
            == 0
    }

    /// The address of the picture for a token.
    pub fn pixel_url(&self, token: &str) -> String {
        format!("{}/o/{token}.gif", self.base)
    }

    /// The key that lets this program ask the relay for its notes (not the secret itself).
    pub fn ask_key(&self) -> Option<String> {
        self.mac(b"ask").map(|m| hex(&m))
    }

    /// The address that lists what happened to some tokens.
    pub fn ask_url(&self, tokens: &[String]) -> String {
        format!("{}/api/opens?tokens={}", self.base, tokens.join(","))
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The HTML part of a tracked message: the text as written, the sentence that says what the
/// picture does, and the picture.
pub fn tracked_html(text: &str, pixel_url: &str) -> String {
    let mut out = String::with_capacity(text.len() + 400);
    out.push_str("<!DOCTYPE html><html><body>");
    out.push_str("<div style=\"white-space:pre-wrap;font-family:sans-serif;font-size:14px\">");
    out.push_str(&escape(text));
    out.push_str("</div>");
    out.push_str("<p style=\"color:#666;font-family:sans-serif;font-size:12px\">");
    out.push_str(&escape(NOTICE));
    out.push_str("</p>");
    out.push_str("<img src=\"");
    out.push_str(&escape(pixel_url));
    out.push_str("\" width=\"1\" height=\"1\" alt=\"\" style=\"border:0\">");
    out.push_str("</body></html>");
    out
}

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + s.len() / 8);
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

/// What the relay says about one message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub token: String,
    /// Seconds since 1970 of the first and the latest fetch.
    pub first: i64,
    pub last: i64,
    /// How many times the picture was fetched.
    pub count: u32,
    /// True when every fetch looked automatic (a provider's picture loader).
    pub automatic: bool,
}

#[derive(Deserialize)]
struct Wire {
    t: String,
    first: i64,
    last: i64,
    n: u32,
    #[serde(default)]
    auto: bool,
}

/// Reads the relay's answer; damaged or odd entries are skipped, never trusted.
pub fn parse_opens(body: &[u8], asked: &[String]) -> Vec<Opened> {
    let Ok(list) = serde_json::from_slice::<Vec<Wire>>(body) else {
        return Vec::new();
    };
    list.into_iter()
        .filter(|w| {
            asked.iter().any(|a| a == &w.t)
                && w.first > 0
                && w.last >= w.first
                && w.n > 0
                && w.n <= 1_000_000
        })
        .map(|w| Opened {
            token: w.t,
            first: w.first,
            last: w.last,
            count: w.n,
            automatic: w.auto,
        })
        .collect()
}

/// Asks the relay what happened to these messages (at most [`MAX_TOKENS_PER_ASK`] at a time).
/// Any failure is "nothing to report": the next ask will try again.
pub async fn fetch_opens(http: &HttpTransport, relay: &Relay, tokens: &[String]) -> Vec<Opened> {
    let mut found = Vec::new();
    for chunk in tokens.chunks(MAX_TOKENS_PER_ASK) {
        if !chunk.iter().all(|t| relay.token_is_ours(t)) {
            continue;
        }
        let Some(key) = relay.ask_key() else {
            return found;
        };
        let Ok(reply) = http.get_authorized(&relay.ask_url(chunk), &key).await else {
            return found;
        };
        if reply.status != 200 {
            return found;
        }
        found.extend(parse_opens(&reply.body, chunk));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relay() -> Relay {
        Relay::new("https://opens.example.net", Zeroizing::new([7u8; 32])).unwrap()
    }

    #[test]
    fn only_a_plain_https_host_is_accepted_as_relay() {
        assert_eq!(
            parse_base(" https://opens.example.net/ ").as_deref(),
            Some("https://opens.example.net")
        );
        assert_eq!(
            parse_base("https://opens.example.net:8443").as_deref(),
            Some("https://opens.example.net:8443")
        );
        for bad in [
            "",
            "http://opens.example.net",
            "https://user:pw@opens.example.net",
            "https://opens.example.net/path",
            "https://opens.example.net/?q=1",
            "https://opens.example.net/#x",
            "https://localhost",
            "https://192.168.1.4",
            "https://127.0.0.1",
            "https://opens.example.net bad",
            "ftp://opens.example.net",
            "opens.example.net",
        ] {
            assert_eq!(parse_base(bad), None, "{bad}");
        }
    }

    #[test]
    fn tokens_are_signed_unique_and_checked() {
        let r = relay();
        let a = r.new_token().unwrap();
        let b = r.new_token().unwrap();
        assert_ne!(a, b);
        assert_eq!(a.len(), TOKEN_CHARS);
        assert!(r.token_is_ours(&a));
        // Another secret, a cut or changed token, and rubbish are all refused.
        let other = Relay::new("https://opens.example.net", Zeroizing::new([8u8; 32])).unwrap();
        assert!(!other.token_is_ours(&a));
        assert!(!r.token_is_ours(&a[..TOKEN_CHARS - 1]));
        let mut changed = a.clone().into_bytes();
        changed[3] = if changed[3] == b'A' { b'B' } else { b'A' };
        assert!(!r.token_is_ours(&String::from_utf8(changed).unwrap()));
        assert!(!r.token_is_ours("not a token"));
        assert!(!r.token_is_ours(""));
    }

    #[test]
    fn the_secret_round_trips_and_is_never_printed() {
        let s = new_secret().unwrap();
        let text = secret_text(&s);
        assert_eq!(*parse_secret(&text).unwrap(), *s);
        assert!(parse_secret("short").is_none());
        assert!(!format!("{:?}", relay()).contains(&secret_text(&[7u8; 32])));
    }

    #[test]
    fn interop_with_the_relay() {
        // The same values are used by `relay/worker.test.js`, so the program and the relay are
        // proven to agree on how a token is signed and on the key for asking.
        let r = Relay::new("https://relay.example.net", Zeroizing::new([7u8; 32])).unwrap();
        let id: [u8; 16] = std::array::from_fn(|i| i as u8);
        let token = r.token_for(&id).unwrap();
        assert_eq!(token, "AAECAwQFBgcICQoLDA0OD-JTWWy_koaPHGxgK5XEqXM");
        assert!(r.token_is_ours(&token));
        assert_eq!(
            r.ask_key().unwrap(),
            "7ce2c219330ec51d5d4313447e8fdeac8490688244b3a4d86f75b76ed8a1a4d3"
        );
        assert_eq!(
            secret_text(&[7u8; 32]),
            "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc"
        );
    }

    #[test]
    fn the_ask_key_is_not_the_secret() {
        let r = relay();
        assert_eq!(r.ask_key().unwrap().len(), 64);
        assert_ne!(r.ask_key().unwrap(), secret_text(&[7u8; 32]));
    }

    #[test]
    fn the_html_part_says_what_the_picture_does_and_escapes_the_text() {
        let r = relay();
        let t = r.new_token().unwrap();
        let html = tracked_html("Hi <b>&\"there\"</b>\nbye", &r.pixel_url(&t));
        assert!(html.contains("Hi &lt;b&gt;&amp;&quot;there&quot;&lt;/b&gt;\nbye"));
        assert!(html.contains("tells the sender when it is opened"));
        assert!(html.contains(&format!("https://opens.example.net/o/{t}.gif")));
        assert!(!html.contains("<b>"));
        assert!(!html.to_lowercase().contains("<script"));
    }

    #[test]
    fn the_relays_answer_is_read_carefully() {
        let asked = vec!["aaa".to_owned(), "bbb".to_owned()];
        let body = br#"[
            {"t":"aaa","first":100,"last":200,"n":3,"auto":false},
            {"t":"bbb","first":100,"last":90,"n":1},
            {"t":"zzz","first":100,"last":200,"n":1},
            {"t":"aaa","first":0,"last":200,"n":1},
            {"t":"aaa","first":5,"last":6,"n":0}
        ]"#;
        let got = parse_opens(body, &asked);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].token, "aaa");
        assert_eq!((got[0].first, got[0].last, got[0].count), (100, 200, 3));
        assert!(parse_opens(b"nonsense", &asked).is_empty());
        assert!(parse_opens(b"{}", &asked).is_empty());
    }
}
