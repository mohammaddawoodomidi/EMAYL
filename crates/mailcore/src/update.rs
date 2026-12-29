// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! "Is there a newer version?" It only **tells**: nothing is downloaded or installed.
//!
//! The question goes to the public release list of the project on github.com (the address
//! is fixed when the program is built). The answer is trusted only as far as it is checked:
//! the version must be a plain number like `1.2.3`, and the page it names must be a release
//! page of that same project.

use serde::Deserialize;

use crate::oauth::HttpTransport;

/// A newer release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// For example `0.3.0` (no leading `v`).
    pub version: String,
    /// The release page, always `https://github.com/<owner>/<name>/releases/...`.
    pub url: String,
}

/// `owner/name`, letters, digits, `.`, `_`, `-` only.
pub fn valid_repo(repo: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && p.len() <= 100
            && p != "."
            && p != ".."
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    repo.split_once('/')
        .is_some_and(|(o, n)| part(o) && part(n) && !n.contains('/'))
}

pub fn api_url(repo: &str) -> Option<String> {
    valid_repo(repo).then(|| format!("https://api.github.com/repos/{repo}/releases/latest"))
}

/// `1.2.3` (also `v1.2.3`) as numbers. Anything with a suffix (`-beta`, `+build`) or not
/// 2 to 4 plain numbers is not a release version.
fn numbers(v: &str) -> Option<Vec<u64>> {
    let v = v.trim().strip_prefix('v').unwrap_or(v.trim());
    let parts: Vec<u64> = v
        .split('.')
        .map(|p| {
            (!p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()))
                .then(|| p.parse().ok())
                .flatten()
        })
        .collect::<Option<_>>()?;
    (2..=4).contains(&parts.len()).then_some(parts)
}

/// Whether `candidate` is a higher plain version than `current`.
pub fn is_newer(current: &str, candidate: &str) -> bool {
    let (Some(mut a), Some(mut b)) = (numbers(current), numbers(candidate)) else {
        return false;
    };
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    b > a
}

#[derive(Deserialize)]
struct Latest {
    tag_name: Option<String>,
    html_url: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// Reads GitHub's "latest release" answer. `None` if it is not newer than `current`, is a
/// draft or pre-release, or does not look right.
pub fn parse_latest(body: &[u8], repo: &str, current: &str) -> Option<Release> {
    if !valid_repo(repo) {
        return None;
    }
    let l: Latest = serde_json::from_slice(body).ok()?;
    if l.draft || l.prerelease {
        return None;
    }
    let tag = l.tag_name?;
    let url = l.html_url?;
    if !is_newer(current, &tag) {
        return None;
    }
    let prefix = format!("https://github.com/{repo}/releases/");
    let same_project = url.len() > prefix.len()
        && url.is_char_boundary(prefix.len())
        && url[..prefix.len()].eq_ignore_ascii_case(&prefix)
        && !url.chars().any(|c| c.is_control() || c.is_whitespace());
    if !same_project {
        return None;
    }
    let version = tag
        .trim()
        .strip_prefix('v')
        .unwrap_or(tag.trim())
        .to_owned();
    Some(Release { version, url })
}

/// Asks once. Any failure (offline, rate limit, odd answer) is simply "nothing to report".
pub async fn check(http: &HttpTransport, repo: &str, current: &str) -> Option<Release> {
    let url = api_url(repo)?;
    let reply = http.get_json(&url).await.ok()?;
    if reply.status != 200 {
        return None;
    }
    parse_latest(&reply.body, repo, current)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(tag: &str, url: &str, draft: bool, pre: bool) -> Vec<u8> {
        format!(
            r#"{{"tag_name":"{tag}","html_url":"{url}","draft":{draft},"prerelease":{pre},"body":"x"}}"#
        )
        .into_bytes()
    }

    #[test]
    fn versions_compare_as_numbers_not_as_text() {
        assert!(is_newer("0.2.0", "v0.3.0"));
        assert!(is_newer("0.2.0", "0.2.1"));
        assert!(is_newer("0.9.0", "0.10.0"), "10 is more than 9");
        assert!(is_newer("0.2", "0.2.0.1"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.3.0", "0.2.9"));
        assert!(!is_newer("0.2.0", "v0.2"), "same version written shorter");
    }

    #[test]
    fn odd_versions_are_never_newer() {
        for bad in [
            "",
            "v",
            "1",
            "1.2.3.4.5",
            "1.x.0",
            "1.2.3-beta",
            "1.2.3+b",
            "-1.0.0",
            "1..0",
            "99999999999.0.0",
            "latest",
            "1.2.3 ",
        ] {
            // "1.2.3 " trims to a plain version, so it is the one allowed form.
            if bad == "1.2.3 " {
                assert!(is_newer("0.2.0", bad));
            } else {
                assert!(!is_newer("0.2.0", bad), "{bad:?}");
            }
        }
        assert!(!is_newer("garbage", "9.9.9"));
    }

    #[test]
    fn only_a_wellformed_repository_name_is_asked() {
        assert!(valid_repo("someone/emayl"));
        assert!(valid_repo("a-b_c.d/e.f"));
        for bad in [
            "", "x", "a/", "/b", "a/b/c", "a b/c", "a/b?x=1", "../x", "a/..", "a/b#", "a/b\n",
            "é/x",
        ] {
            assert!(!valid_repo(bad), "{bad:?}");
            assert!(api_url(bad).is_none());
        }
        assert_eq!(
            api_url("someone/emayl").unwrap(),
            "https://api.github.com/repos/someone/emayl/releases/latest"
        );
    }

    #[test]
    fn a_newer_release_of_this_project_is_reported() {
        let body = answer(
            "v0.3.0",
            "https://github.com/someone/emayl/releases/tag/v0.3.0",
            false,
            false,
        );
        let r = parse_latest(&body, "someone/emayl", "0.2.0").unwrap();
        assert_eq!(r.version, "0.3.0");
        assert_eq!(
            r.url,
            "https://github.com/someone/emayl/releases/tag/v0.3.0"
        );
        // Same or older: nothing to say.
        assert!(parse_latest(&body, "someone/emayl", "0.3.0").is_none());
        assert!(parse_latest(&body, "someone/emayl", "1.0.0").is_none());
    }

    #[test]
    fn drafts_prereleases_and_foreign_or_odd_links_are_ignored() {
        let ok = "https://github.com/someone/emayl/releases/tag/v0.3.0";
        assert!(
            parse_latest(&answer("v0.3.0", ok, true, false), "someone/emayl", "0.2.0").is_none()
        );
        assert!(
            parse_latest(&answer("v0.3.0", ok, false, true), "someone/emayl", "0.2.0").is_none()
        );
        for url in [
            "https://evil.example/someone/emayl/releases/tag/v0.3.0",
            "https://github.com/other/emayl/releases/tag/v0.3.0",
            "https://github.com/someone/emayl/releases",
            "https://github.com.evil.example/someone/emayl/releases/x",
            "http://github.com/someone/emayl/releases/tag/v0.3.0",
            "https://github.com/someone/emayl/releases/tag/v0.3.0 evil",
            "",
        ] {
            assert!(
                parse_latest(
                    &answer("v0.3.0", url, false, false),
                    "someone/emayl",
                    "0.2.0"
                )
                .is_none(),
                "{url:?}"
            );
        }
        assert!(parse_latest(b"not json", "someone/emayl", "0.2.0").is_none());
        assert!(parse_latest(b"{}", "someone/emayl", "0.2.0").is_none());
        assert!(parse_latest(&answer("v0.3.0", ok, false, false), "bad repo", "0.2.0").is_none());
    }
}
