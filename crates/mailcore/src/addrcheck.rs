// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Catching a mistyped address before it is used: an address that is one letter away from one
//! the person certainly has (their own accounts, or someone who has written to them) is most
//! likely a typo of it.

/// Gmail ignores dots and anything after a plus sign in the part before the @, so these are the
/// same mailbox. Used so that such spellings are not reported as typos of each other.
fn canonical(address: &str) -> String {
    let a = address.trim().to_lowercase();
    match a.rsplit_once('@') {
        Some((local, domain)) if domain == "gmail.com" || domain == "googlemail.com" => {
            let local = local.split('+').next().unwrap_or(local).replace('.', "");
            format!("{local}@gmail.com")
        }
        _ => a,
    }
}

/// Whether the two differ by exactly one inserted, removed or changed letter, or by two
/// neighbouring letters swapped.
pub(crate) fn one_edit_apart(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let (la, lb) = (a.len(), b.len());
    if la.abs_diff(lb) > 1 || a == b {
        return false;
    }
    // Skip what both start with and what both end with; one edit leaves at most one letter
    // (or two swapped letters) in the middle.
    let mut start = 0;
    while start < la && start < lb && a[start] == b[start] {
        start += 1;
    }
    let (mut ea, mut eb) = (la, lb);
    while ea > start && eb > start && a[ea - 1] == b[eb - 1] {
        ea -= 1;
        eb -= 1;
    }
    let (ma, mb) = (&a[start..ea], &b[start..eb]);
    match (ma.len(), mb.len()) {
        (1, 1) | (1, 0) | (0, 1) => true,
        (2, 2) => ma[0] == mb[1] && ma[1] == mb[0],
        _ => false,
    }
}

/// The address from `known` that `typed` is probably a mistyped version of, if any. Nothing is
/// suggested for an address that is itself known, or that is too short to judge.
pub fn probably_meant<'a>(typed: &str, known: &'a [String]) -> Option<&'a str> {
    let typed_c = canonical(typed);
    if typed_c.chars().count() < 8 {
        return None;
    }
    if known.iter().any(|k| canonical(k) == typed_c) {
        return None;
    }
    known
        .iter()
        .find(|k| one_edit_apart(&canonical(k), &typed_c))
        .map(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> Vec<String> {
        vec![
            "sam.rivera@example.com".to_owned(),
            "lee.kim@mail.northwind.example".to_owned(),
            "maria@acme.io".to_owned(),
        ]
    }

    #[test]
    fn a_missing_letter_and_a_changed_letter_are_caught() {
        let k = known();
        // A letter missing in the part before the @.
        assert_eq!(
            probably_meant("sam.rivra@example.com", &k),
            Some("sam.rivera@example.com")
        );
        // A letter changed in the domain.
        assert_eq!(
            probably_meant("lee.kim@mail.northwnd.example", &k),
            Some("lee.kim@mail.northwind.example")
        );
    }

    #[test]
    fn extra_swapped_and_capital_letters() {
        let k = known();
        assert_eq!(probably_meant("maria@acmme.io", &k), Some("maria@acme.io"));
        assert_eq!(probably_meant("mraia@acme.io", &k), Some("maria@acme.io"));
        assert_eq!(probably_meant("Maria@ACME.io", &k), None, "same address");
    }

    #[test]
    fn known_addresses_and_unrelated_ones_are_left_alone() {
        let k = known();
        assert_eq!(probably_meant("maria@acme.io", &k), None);
        assert_eq!(probably_meant("someone.else@example.org", &k), None);
        // Two letters away is not a near miss.
        assert_eq!(probably_meant("marta@acme.co", &k), None);
        // Too short to judge.
        assert_eq!(probably_meant("a@b.io", &["a@c.io".to_owned()]), None);
    }

    #[test]
    fn gmail_spellings_of_the_same_mailbox_are_not_typos_of_each_other() {
        let k = vec!["pat.lee@gmail.com".to_owned()];
        assert_eq!(probably_meant("patlee@gmail.com", &k), None);
        assert_eq!(probably_meant("pat.lee+news@googlemail.com", &k), None);
        // But a dotted spelling with a real mistake still is.
        assert_eq!(
            probably_meant("pa.tle@gmail.com", &k),
            Some("pat.lee@gmail.com")
        );
    }

    #[test]
    fn nothing_known_means_nothing_suggested_and_odd_text_does_not_panic() {
        assert_eq!(probably_meant("sam.rivra@example.com", &[]), None);
        let k = vec!["ünï@exämple.com".to_owned()];
        let _ = probably_meant("ün@exämple.com", &k);
        let _ = probably_meant("", &k);
    }
}
