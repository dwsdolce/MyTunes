//! Text keys for sorting and searching.

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// Lower case without accents: "Dvořák" -> "dvorak".
pub fn fold(s: &str) -> String {
    s.nfkd().filter(|c| !is_combining_mark(*c)).flat_map(char::to_lowercase).collect()
}

/// Folded words separated by single spaces, punctuation removed.
pub fn words(s: &str) -> String {
    let s: String = fold(s).chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Sort key that ignores case, accents, punctuation and a leading English
/// article, orders numbers by value ("Op. 9" before "Op. 10") and puts names
/// that start with a number after the letters, as iTunes does.
pub fn sort_key(s: &str) -> String {
    let w = words(s);
    let rest = ["the ", "an ", "a "].iter().find_map(|a| w.strip_prefix(a)).unwrap_or(&w);
    let mut out = String::with_capacity(rest.len() + 8);
    if rest.starts_with(|c: char| c.is_ascii_digit()) {
        out.push('\u{7e}');
    }
    let mut digits = String::new();
    for c in rest.chars().chain(['\0']) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if !digits.is_empty() {
            out.push_str(&format!("{digits:0>8}"));
            digits.clear();
        }
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_like_itunes() {
        let mut v = vec!["10cc", "The Beatles", "Symphony No. 10", "Élan", "Symphony No. 9", "Adele", "A", "\"Heroes\""];
        v.sort_by_key(|s| sort_key(s));
        assert_eq!(v, ["A", "Adele", "The Beatles", "Élan", "\"Heroes\"", "Symphony No. 9", "Symphony No. 10", "10cc"]);
    }
}
