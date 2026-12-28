//! Splits composer tags into people. The rules and test cases follow
//! TuneTidy's `composers.py` (as of its commit 7644080).

use std::sync::LazyLock;

use fancy_regex::{Captures, Regex};

use crate::text;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// As shown in the browser: first name first, with any dates.
    pub label: String,
    /// Without dates, e.g. "Thomas Morley".
    pub name: String,
}

impl Person {
    /// Equal for the same name however it is dated, capitalised or accented.
    pub fn key(&self) -> String {
        let k = text::words(&self.name);
        k.split(' ').filter(|w| *w != "sir").collect::<Vec<_>>().join(" ")
    }
}

const PARTICLES: &[&str] = &[
    "de", "da", "di", "del", "della", "van", "von", "der", "den", "le", "la", "du", "dos", "das", "ten", "ter",
];

fn re(s: &str) -> Regex {
    Regex::new(s).expect("valid pattern")
}

static SEP: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?i)\s*(?:/|;|\+|(?<=\S)\s+[-–—]+\s+(?=\S)|(?<!\b\w)&(?!\w\b)|\band\b|\barr(?:anged)?\.?(?:\s+by)?\b",
        r"|\btrans(?:cribed)?\.?(?:\s+by)?\b|\borch(?:estrated)?\.?(?:\s+by)?\b|\bed\.(?:\s+by\b)?",
        r"|\bedited\s+by\b|\b(?:words|music|lyrics|text)\s*:|\bafter\b)\s*"
    ))
});
static ROLE: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?i)[\s,;:/\-]*[(\[]?\s*\b(?:arr(?:anged)?|trans(?:cribed)?|orch(?:estrated)?|ed(?=\.)|edited)\b\.?",
        r"(?:\s*(?:&|and)\s*adapted)?(?:\s+by\b)?\s*:?\s*"
    ))
});
static PAREN_ROLE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)\(\s*((?:(?:arr|trans|orch|edited|after|words|music|lyrics|text)\b|ed\.)[^()]*)\)")
});
pub(crate) static DATE: LazyLock<Regex> = LazyLock::new(|| re(r"\([^()]*\d{3,4}[^()]*\)"));
static DATE_THEN_NAME: LazyLock<Regex> = LazyLock::new(|| re(r"(\([^()]*\d{3,4}[^()]*\))\s*(?=[^\s,;/&)\]])"));
static INITIAL: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Z]\.?$"));
static PAREN: LazyLock<Regex> = LazyLock::new(|| re(r"\([^()]*\)"));
static MASK: LazyLock<Regex> = LazyLock::new(|| re("\u{0}([0-9]+)\u{0}"));
static SUFFIX: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:jr|sr|ii|iii|iv)\.?$"));
static COMPANY_SUFFIX: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:inc|ltd|corp|llc|gmbh|plc)\.?$"));
static KEEP_PERIOD: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)(?:\b(?:jr|sr|st|inc|ltd|corp)|(?<!\w)[A-Z])\.$"));
static NOT_A_NAME: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^\s*(?:n\s*/\s*a|n\.?\s*a\.?)\s*$"));
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}' | '\0'))
        .map(|c| if c == '\u{a0}' { ' ' } else { c })
        .collect()
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn without_brackets(s: &str) -> String {
    let s = PAREN.replace_all(s, "");
    let name = collapse(&s);
    let name = name.trim_matches([' ', ',', ';']);
    if KEEP_PERIOD.is_match(name).unwrap_or(false) { name.into() } else { name.trim_matches([' ', '.']).into() }
}

fn is_particle(w: &str) -> bool {
    PARTICLES.contains(&w.to_lowercase().as_str())
}

fn person(raw: &str) -> Person {
    Person { label: collapse(raw), name: without_brackets(raw) }
}

fn is_suffix(s: &str) -> bool {
    SUFFIX.is_match(s.trim()).unwrap_or(false)
}

fn is_initial(s: &str) -> bool {
    INITIAL.is_match(s).unwrap_or(false)
}

/// A name turned round from "Last, First", keeping any dates in the label.
fn turned(name: String, raw: &str) -> Person {
    let dates = PAREN.find(raw).ok().flatten().map(|m| format!(" {}", m.as_str())).unwrap_or_default();
    Person { label: format!("{name}{dates}"), name }
}

/// Commas separate either "Last, First" (one person) or a list of people.
fn split_commas(masked: &str, unmask: &dyn Fn(&str) -> String) -> Vec<Person> {
    let whole = unmask(masked);
    let pieces: Vec<String> =
        masked.split(',').filter(|p| !p.trim().is_empty()).map(|p| unmask(p).trim().to_string()).collect();
    if let [last, suffix, given] = &pieces[..]
        && is_suffix(suffix)
        && without_brackets(last).split_whitespace().count() == 1
    {
        // "Herzog, Jr., A." is A. Herzog Jr.
        let name = [given, last, suffix].map(|p| without_brackets(p)).join(" ");
        return vec![turned(name, &whole)];
    }
    let mut parts: Vec<String> = Vec::new();
    for p in pieces {
        match parts.last_mut() {
            Some(prev) if is_suffix(&p) || COMPANY_SUFFIX.is_match(&p).unwrap_or(false) => *prev += &format!(", {p}"),
            _ => parts.push(p),
        }
    }
    if parts.len() <= 1 {
        return vec![person(&whole)];
    }
    if let [first, second] = &parts[..]
        && !DATE.is_match(first).unwrap_or(false)
    {
        let (last, given) = (without_brackets(first), without_brackets(second));
        let surname_words = last.split_whitespace().filter(|w| !is_particle(w)).count();
        let given_core = given.split_whitespace().filter(|w| !is_particle(w)).count();
        let capitalised =
            given.split_whitespace().all(|w| is_particle(w) || w.starts_with(|c: char| c.is_uppercase()));
        if surname_words == 1 && (1..=3).contains(&given_core) && capitalised {
            return vec![turned(format!("{given} {last}"), second)];
        }
    }
    parts.iter().map(|p| person(p)).collect()
}

/// "G. & I. Gershwin": gives a lone initial the surname of the next person.
fn share_surnames(people: &mut [Person]) {
    for i in 0..people.len().saturating_sub(1) {
        let next: Vec<&str> = people[i + 1].name.split_whitespace().collect();
        if let [initials @ .., surname] = &next[..]
            && !initials.is_empty()
            && initials.iter().all(|w| is_initial(w))
            && is_initial(&people[i].name)
        {
            let name = format!("{} {surname}", people[i].name);
            people[i] = Person { label: name.clone(), name };
        }
    }
}

/// Everyone named in a composer tag, including arrangers.
pub fn split(value: &str) -> Vec<Person> {
    if NOT_A_NAME.is_match(value).unwrap_or(false) {
        return Vec::new();
    }
    let s = clean(value);
    let s = PAREN_ROLE.replace_all(&s, " / $1");
    let s = DATE_THEN_NAME.replace_all(&s, "$1 / ");
    let mut masks: Vec<String> = Vec::new();
    let s = PAREN
        .replace_all(&s, |c: &Captures<str>| {
            masks.push(c[0].to_string());
            format!("\0{}\0", masks.len() - 1)
        })
        .into_owned();
    let unmask = |x: &str| {
        MASK.replace_all(x, |c: &Captures<str>| masks[c[1].parse::<usize>().unwrap()].clone()).into_owned()
    };
    let mut people = Vec::new();
    for piece in SEP.split(&s).filter_map(Result::ok) {
        let piece = piece.trim_matches([' ', ',', ';', ':', '-', '–', '—']).trim_start_matches('.').trim();
        if !piece.is_empty() {
            people.extend(split_commas(piece, &unmask));
        }
    }
    people.retain(|p| !p.name.is_empty());
    share_surnames(&mut people);
    people
}

/// The composers in a composer tag. Arrangers, transcribers and editors are
/// left out, unless the tag names nobody else.
pub fn composers(value: &str) -> Vec<Person> {
    if let Ok(Some(m)) = ROLE.find(value) {
        let before = split(&value[..m.start()]);
        if !before.is_empty() {
            return before;
        }
    }
    split(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &str) -> Vec<String> {
        split(v).into_iter().map(|p| p.name).collect()
    }

    #[test]
    fn splits_like_tunetidy() {
        for (tag, want) in [
            ("A. Coe/C. May", &["A. Coe", "C. May"][..]),
            ("Gilbert & Sullivan", &["Gilbert", "Sullivan"]),
            ("Dowland&Campion", &["Dowland", "Campion"]),
            ("Dowland+Campion", &["Dowland", "Campion"]),
            ("P&P Hartnoll", &["P&P Hartnoll"]),
            ("Adam Duritz, David Bryson", &["Adam Duritz", "David Bryson"]),
            ("words: Psalm 137; music: William Billings", &["Psalm 137", "William Billings"]),
            ("Milan, Luis de", &["Luis de Milan"]),
            ("de Wert, Giaches (1535-1596)", &["Giaches de Wert"]),
            ("A. Herzog, Jr./B. Holiday", &["A. Herzog, Jr.", "B. Holiday"]),
            ("Robert de Visée (c1655-1732/3)", &["Robert de Visée"]),
            ("Anonymous (Arr. Kenton Youngstrom)", &["Anonymous", "Kenton Youngstrom"]),
            ("William Blake (1757-1827) R. Vaugh Williams (1872-1958)", &["William Blake", "R. Vaugh Williams"]),
            ("Name (1600-1650), Other (1700-1750)", &["Name", "Other"]),
            ("Roy L. Belfield Jr.", &["Roy L. Belfield Jr."]),
            ("Johann S.", &["Johann S."]),
            ("Anon.", &["Anon"]),
            ("Page, Steven & Robertson, Ed", &["Steven Page", "Ed Robertson"]),
            ("Treasure Studio, Inc.", &["Treasure Studio, Inc."]),
            ("Durham, E. - Basie, W.", &["E. Durham", "W. Basie"]),
            ("Jean-Baptiste Lully", &["Jean-Baptiste Lully"]),
            ("Paul Simon - Art Garfunkel", &["Paul Simon", "Art Garfunkel"]),
            ("Mendonca, N. - Jobim, A.C.", &["N. Mendonca", "A.C. Jobim"]),
            ("Thomas Morley (c.1557-1602) – William Byrd (c.1540-1623)", &["Thomas Morley", "William Byrd"]),
            ("Lennon-McCartney", &["Lennon-McCartney"]),
            ("Camille Saint-Saëns (1835-1921)", &["Camille Saint-Saëns"]),
            ("G. & I. Gershwin", &["G. Gershwin", "I. Gershwin"]),
            ("P & P Hartnoll", &["P Hartnoll", "P Hartnoll"]),
            ("Simon & Garfunkel", &["Simon", "Garfunkel"]),
            ("J. S. Bach", &["J. S. Bach"]),
            ("Ray Charles, Harry Connick, Jr., Quincy Jones", &["Ray Charles", "Harry Connick, Jr.", "Quincy Jones"]),
            ("Herzog, Jr., A.", &["A. Herzog Jr."]),
            ("Kitchings, I. - Herzog, Jr., A.", &["I. Kitchings", "A. Herzog Jr."]),
            ("M. Roach, O. Brown, Jr.", &["M. Roach", "O. Brown, Jr."]),
            ("Warner Chappell Music, Inc. & John Smith", &["Warner Chappell Music, Inc.", "John Smith"]),
            ("Acme Music Ltd./John Smith", &["Acme Music Ltd.", "John Smith"]),
            ("Nat Adderley", &["Nat Adderley"]),
            ("N/A", &[]),
            ("n/a", &[]),
            ("NA", &[]),
            ("N.A.", &[]),
            ("", &[]),
        ] {
            assert_eq!(names(tag), want, "{tag}");
        }
    }

    #[test]
    fn keeps_dates_in_labels() {
        let labels = |v| composers(v).into_iter().map(|p| p.label).collect::<Vec<_>>();
        assert_eq!(labels("Wagner, Richard (1813-1883)"), ["Richard Wagner (1813-1883)"]);
        assert_eq!(labels("Thomas Morley (1557/8-1602)"), ["Thomas Morley (1557/8-1602)"]);
        assert_eq!(
            labels("Arthur Sullivan (1842-1900)/W. S. Gilbert (1836-1911)"),
            ["Arthur Sullivan (1842-1900)", "W. S. Gilbert (1836-1911)"]
        );
    }

    #[test]
    fn leaves_out_arrangers() {
        for (tag, want) in [
            ("Johann Sebastian Bach (Arr. by Kenton Youngstrom)", "Johann Sebastian Bach"),
            ("Traditional, arranged by Paddy Moloney", "Traditional"),
            ("Trad. Arr: Enya", "Trad"),
            ("W.A. Mozart (ed. Bream)", "W.A. Mozart"),
            ("Thomas Morley (1557/8-1602) arr. Scott Tennant (b. 1962)", "Thomas Morley"),
            ("arr. Ron Andrico", "Ron Andrico"),
            ("Giulio Cesare Barbetta (c.1540-after 1603)", "Giulio Cesare Barbetta"),
        ] {
            let got: Vec<_> = composers(tag).into_iter().map(|p| p.name).collect();
            assert_eq!(got, [want], "{tag}");
        }
    }

    #[test]
    fn the_same_person_has_the_same_key() {
        assert_eq!(composers("Sir Arthur Sullivan")[0].key(), composers("Arthur Sullivan (1842-1900)")[0].key());
    }
}
