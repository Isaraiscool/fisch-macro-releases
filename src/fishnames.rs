// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Fish names: the bestiary list bundled from the Fisch wiki, plus names the harpoon saw swimming that the list
//! lacks. Names are matched ignoring case, spaces and punctuation; typing suggests names and puts typos right.

use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex};

/// One name per line; lines starting with `#` are notes.
const BUNDLED: &str = include_str!("data/fish_names.txt");

/// How many suggestions the field shows.
pub const SUGGESTIONS: usize = 5;

/// The bundled names with their keys.
static BESTIARY: LazyLock<Vec<(String, &'static str)>> =
    LazyLock::new(|| BUNDLED.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')).map(|name| (key(name), name)).collect());

/// Names seen on roaming fish that the bundled list lacks, by key.
static LEARNED: LazyLock<Mutex<BTreeMap<String, String>>> = LazyLock::new(|| Mutex::new(BTreeMap::new()));

/// A name as it is compared: lowercase letters and digits only. "Scalloped Hammerhead" and
/// "scallopedhammerhead" give the same key.
pub fn key(name: &str) -> String {
    name.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}

/// How many names the bundled list has.
#[cfg(test)]
pub fn bestiary_len() -> usize {
    BESTIARY.len()
}

fn is_bestiary_key(wanted: &str) -> bool {
    BESTIARY.iter().any(|(k, _)| k == wanted)
}

/// Whether a word is put in front of a fish's name: Shiny, Sparkling, Big, Giant or a mutation.
fn is_prefix(word: &str) -> bool {
    crate::appraise::NAME_PREFIXES.iter().chain(crate::appraise::MUTATIONS.iter()).any(|prefix| prefix.eq_ignore_ascii_case(word))
}

/// The words of a roaming fish model's name, without a trailing number: "Big_Albino_Cod_1234" gives
/// Big, Albino, Cod.
fn words(name: &str) -> Vec<&str> {
    let mut words: Vec<&str> = name.split(|c: char| c.is_whitespace() || c == '_').filter(|word| !word.is_empty()).collect();
    while words.len() > 1 && words.last().is_some_and(|word| word.chars().all(|c| c.is_ascii_digit())) {
        words.pop();
    }
    words
}

/// Every key a roaming fish's name may stand for: the whole name, then the name with one, two... of its
/// leading Shiny, size and mutation words taken off. "Frozen Char" keeps "frozenchar" as well as "char".
fn candidate_keys(name: &str) -> Vec<String> {
    let words = words(name);
    let mut keys = vec![key(&words.join(" "))];
    for skip in 1..words.len() {
        if !is_prefix(words[skip - 1]) {
            break;
        }
        keys.push(key(&words[skip..].join(" ")));
    }
    keys
}

/// Whether a roaming fish's name is one of the wanted names (given as keys).
pub fn is_listed(roaming_name: &str, wanted: &[String]) -> bool {
    !wanted.is_empty() && candidate_keys(roaming_name).iter().any(|candidate| wanted.contains(candidate))
}

/// The fish's own name in a roaming fish's name, without its leading Shiny, size and mutation words or its number.
/// A prefix word is kept when the name with it is a known fish ("Frozen Char").
pub fn base_name(roaming_name: &str) -> String {
    let words = words(roaming_name);
    let mut start = 0;
    while start + 1 < words.len() && is_prefix(words[start]) && !is_bestiary_key(&key(&words[start..].join(" "))) {
        start += 1;
    }
    words[start..].join(" ")
}

/// Notes a roaming fish's name: a fish the bundled list lacks is offered in the suggestions from now on.
pub fn learn(roaming_name: &str) {
    let name = base_name(roaming_name);
    let wanted = key(&name);
    if wanted.len() < 2 || wanted.chars().all(|c| c.is_ascii_digit()) || is_bestiary_key(&wanted) {
        return;
    }
    if let Ok(mut learned) = LEARNED.lock() {
        learned.entry(wanted).or_insert(name);
    }
}

/// The edit distance between two keys, counting a swap of two neighbouring letters as one edit.
fn distance(a: &[u8], b: &[u8]) -> usize {
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (rows[i - 1][j] + 1).min(rows[i][j - 1] + 1).min(rows[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()]
}

/// How many typos a typed key of this length may have.
fn allowed_typos(len: usize) -> usize {
    match len {
        0..=2 => 0,
        3..=5 => 1,
        _ => len.div_ceil(4),
    }
}

/// How well a name fits what was typed: lower is better, `None` when it does not fit.
/// Tiers: 0 the same name, 1 the name starts with it, 2 a word of the name starts with it, 3 the whole name with a
/// few typos, 4 the start of the name with a few typos.
fn score(typed: &str, name_key: &str, name: &str) -> Option<(u8, usize)> {
    if name_key == typed {
        return Some((0, 0));
    }
    if name_key.starts_with(typed) {
        return Some((1, name_key.len() - typed.len()));
    }
    if typed.len() >= 2 && name.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| key(word).starts_with(typed)) {
        return Some((2, name_key.len()));
    }
    let typos = allowed_typos(typed.len());
    if typos == 0 {
        return None;
    }
    let whole = distance(typed.as_bytes(), name_key.as_bytes());
    if whole <= typos {
        return Some((3, whole));
    }
    let start = (typed.len().saturating_sub(1)..=typed.len() + 1)
        .filter(|len| *len <= name_key.len() && *len > 0)
        .map(|len| distance(typed.as_bytes(), &name_key.as_bytes()[..len]))
        .min()?;
    (start <= typos).then_some((4, start))
}

/// The names that fit what was typed, best first, at most `limit`: the bestiary and the learned names.
pub fn suggest(typed: &str, limit: usize) -> Vec<String> {
    let typed = key(typed);
    if typed.is_empty() {
        return Vec::new();
    }
    let learned: Vec<(String, String)> = LEARNED.lock().map(|learned| learned.iter().map(|(k, n)| (k.clone(), n.clone())).collect()).unwrap_or_default();
    let all = BESTIARY.iter().map(|(k, n)| (k.as_str(), *n)).chain(learned.iter().map(|(k, n)| (k.as_str(), n.as_str())));
    let mut fits: Vec<((u8, usize), &str)> = all.filter_map(|(name_key, name)| score(&typed, name_key, name).map(|s| (s, name))).collect();
    fits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.len().cmp(&b.1.len())).then_with(|| a.1.cmp(b.1)));
    let mut out: Vec<String> = Vec::new();
    for (_, name) in fits {
        if !out.iter().any(|kept| kept.eq_ignore_ascii_case(name)) {
            out.push(name.to_string());
        }
        if out.len() == limit {
            break;
        }
    }
    out
}

/// The names among `names` that fit what was typed, best first, at most `limit`, by the same rules as fish
/// names (case, spaces and typos don't matter).
pub fn suggest_among<'a>(names: impl Iterator<Item = &'a str>, typed: &str, limit: usize) -> Vec<String> {
    let typed = key(typed);
    if typed.is_empty() {
        return Vec::new();
    }
    let mut fits: Vec<((u8, usize), &str)> = names.filter_map(|name| score(&typed, &key(name), name).map(|s| (s, name))).collect();
    fits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.len().cmp(&b.1.len())).then_with(|| a.1.cmp(b.1)));
    let mut out: Vec<String> = Vec::new();
    for (_, name) in fits {
        if !out.iter().any(|kept| kept.eq_ignore_ascii_case(name)) {
            out.push(name.to_string());
        }
        if out.len() == limit {
            break;
        }
    }
    out
}

/// The rod enchant names, bundled from the Fisch wiki.
const ENCHANTS: &str = include_str!("data/enchant_names.txt");

/// The enchant names that fit what was typed, best first.
pub fn suggest_enchant(typed: &str) -> Vec<String> {
    suggest_among(ENCHANTS.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')), typed, SUGGESTIONS)
}

/// The name meant by what was typed: the best suggestion, typos put right. `None` when nothing fits. The field
/// adds the top suggestion on Enter, which is this.
#[cfg(test)]
pub fn correct(typed: &str) -> Option<String> {
    suggest(typed, 1).into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enchants_are_suggested_from_part_of_a_name_or_with_a_typo() {
        assert_eq!(suggest_enchant("storm").first().map(String::as_str), Some("Storming"));
        assert_eq!(suggest_enchant("seaking").first().map(String::as_str), Some("Sea King"));
        assert_eq!(suggest_enchant("cryogenik").first().map(String::as_str), Some("Cryogenic"));
        assert!(suggest_enchant("").is_empty());
    }

    #[test]
    fn the_bundled_list_has_the_bestiary() {
        assert!(bestiary_len() > 1000, "{}", bestiary_len());
        assert!(BESTIARY.iter().any(|(_, name)| *name == "Scalloped Hammerhead"));
        assert!(BESTIARY.iter().all(|(_, name)| !name.starts_with('#')));
    }

    #[test]
    fn keys_ignore_case_spaces_and_punctuation() {
        assert_eq!(key("Scalloped Hammerhead"), "scallopedhammerhead");
        assert_eq!(key(" scallopedHAMMERhead "), "scallopedhammerhead");
        assert_eq!(key("Neptune's Nibbler"), "neptunesnibbler");
    }

    #[test]
    fn a_roaming_fish_matches_with_its_prefixes_and_number() {
        let wanted = vec![key("Scalloped Hammerhead")];
        for name in ["Scalloped Hammerhead", "scalloped_hammerhead_1234", "Shiny Big Albino Scalloped Hammerhead", "Sparkling Giant Frozen Scalloped Hammerhead_7"] {
            assert!(is_listed(name, &wanted), "{name}");
        }
        assert!(!is_listed("Great Hammerhead Shark", &wanted));
        assert!(!is_listed("Hammerhead", &wanted));
        assert!(!is_listed("Scalloped Hammerhead", &[]));
        // A mutation word that is part of the fish's own name still matches.
        assert!(is_listed("Frozen Char_12", &[key("Frozen Char")]));
        assert!(is_listed("Albino Frozen Char", &[key("Frozen Char")]));
    }

    #[test]
    fn the_base_name_drops_prefixes_but_keeps_a_known_name() {
        assert_eq!(base_name("Shiny Big Albino Cod_1234"), "Cod");
        assert_eq!(base_name("Frozen Char"), "Frozen Char");
        assert_eq!(base_name("Giant"), "Giant");
    }

    #[test]
    fn typos_are_put_right() {
        assert_eq!(correct("scaloped hamerhead").as_deref(), Some("Scalloped Hammerhead"));
        assert_eq!(correct("scallopedhammerhead").as_deref(), Some("Scalloped Hammerhead"));
        assert_eq!(correct("Scalloped hammerhead").as_deref(), Some("Scalloped Hammerhead"));
        assert_eq!(correct("greenlnad shrak").as_deref(), Some("Greenland Shark"));
        assert_eq!(correct("zzzzqqqqxxxx"), None);
        assert_eq!(correct("  "), None);
    }

    #[test]
    fn suggestions_rank_the_exact_name_then_starts_then_words() {
        let found = suggest("cod", 10);
        assert_eq!(found.first().map(String::as_str), Some("Cod"), "{found:?}");
        let starts = found.iter().position(|name| key(name).starts_with("cod") && name != "Cod");
        let word = found.iter().position(|name| !key(name).starts_with("cod") && key(name).contains("cod"));
        if let (Some(starts), Some(word)) = (starts, word) {
            assert!(starts < word, "{found:?}");
        }
        let hammer = suggest("hammer", SUGGESTIONS);
        assert!(hammer.iter().any(|name| name == "Scalloped Hammerhead"), "{hammer:?}");
        assert!(suggest("scal", SUGGESTIONS).len() <= SUGGESTIONS);
        // A typo while typing the start still finds the name.
        assert!(suggest("scalop", SUGGESTIONS).iter().any(|name| name == "Scalloped Hammerhead"));
    }

    #[test]
    fn a_name_seen_swimming_is_learned_for_the_suggestions() {
        assert!(suggest("Zorblaxfin", 5).is_empty());
        learn("Shiny Albino Zorblaxfin_99");
        assert_eq!(suggest("zorblax", 5), vec!["Zorblaxfin".to_string()]);
        learn("Cod_1");
        assert_eq!(suggest("cod", 50).iter().filter(|name| name.as_str() == "Cod").count(), 1);
    }
}
