//! One tokenizer and one order for the server's index and offline clients. Word scores are
//! integers and use no document frequency, because that would depend on documents that the
//! reader may not see.

use orbit_types::Document;
use std::{
    cmp::{Ordering, Reverse},
    collections::BTreeMap,
};
use unicode_normalization::UnicodeNormalization;

const MAX_TERMS: usize = 8;
const JOSA: [&str; 19] = [
    "에서는",
    "으로",
    "에서",
    "에게",
    "까지",
    "부터",
    "이란",
    "이랑",
    "은",
    "는",
    "이",
    "가",
    "을",
    "를",
    "의",
    "에",
    "와",
    "과",
    "도",
];

pub fn normalize(text: &str) -> String {
    text.nfc().collect::<String>().to_lowercase()
}

/// Runs of letters and digits. `- . / : ,` stay inside a run between two digits, which keeps
/// `2026-03-14`, `1,250,000` and `09:30` whole.
pub fn words(normalized: &str) -> impl Iterator<Item = &str> {
    let mut rest = normalized;
    std::iter::from_fn(move || {
        let word = &rest[rest.find(char::is_alphanumeric)?..];
        let mut end = word.len();
        let mut previous = ' ';
        let mut chars = word.char_indices().peekable();
        while let Some((at, c)) = chars.next() {
            let joins = matches!(c, '-' | '.' | '/' | ':' | ',')
                && previous.is_ascii_digit()
                && chars.peek().is_some_and(|(_, next)| next.is_ascii_digit());
            if !c.is_alphanumeric() && !joins {
                end = at;
                break;
            }
            previous = c;
        }
        rest = &word[end..];
        Some(&word[..end])
    })
}

/// The words to look for, without Korean particles.
pub fn terms(query: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in words(&normalize(query)) {
        let stem = JOSA
            .iter()
            .filter_map(|particle| word.strip_suffix(particle))
            .find(|stem| stem.chars().nth(1).is_some())
            .unwrap_or(word);
        if !out.iter().any(|term| term == stem) {
            out.push(stem.to_owned());
        }
    }
    out.truncate(MAX_TERMS);
    out
}

/// How often one term occurs in one document: as a whole word, or inside a longer one. The name
/// of the source counts as a part of the body.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hits {
    pub title_exact: u32,
    pub title_part: u32,
    pub body_exact: u32,
    pub body_part: u32,
}

impl Hits {
    fn any(self) -> bool {
        self != Self::default()
    }

    pub fn weight(self) -> u32 {
        let title = match (self.title_exact, self.title_part) {
            (0, 0) => 0,
            (0, _) => 6,
            _ => 8,
        };
        title + (self.body_exact + self.body_part).min(3) + u32::from(self.body_exact > 0)
    }
}

/// Best first: score, then the newest, then the id.
pub fn order<I: Ord>(a: (u32, i64, &I), b: (u32, i64, &I)) -> Ordering {
    (Reverse(a.0), Reverse(a.1), a.2).cmp(&(Reverse(b.0), Reverse(b.1), b.2))
}

fn hits(document: &Document, terms: &[String]) -> Vec<Hits> {
    let mut out = vec![Hits::default(); terms.len()];
    let Document {
        title,
        source,
        text,
        ..
    } = document;
    for (in_title, text) in [(true, title), (false, source), (false, text)] {
        for word in words(&normalize(text)) {
            for (hit, term) in out.iter_mut().zip(terms) {
                if word.contains(term.as_str()) {
                    *match (in_title, word == term) {
                        (true, true) => &mut hit.title_exact,
                        (true, false) => &mut hit.title_part,
                        (false, true) => &mut hit.body_exact,
                        (false, false) => &mut hit.body_part,
                    } += 1;
                }
            }
        }
    }
    out
}

/// Documents with every term come first, in [`order`]. Then come documents whose vector points
/// the same way as the sum of the documents with at least one term.
pub fn rank<'a>(query: &str, documents: impl Iterator<Item = &'a Document>) -> Vec<&'a Document> {
    let terms = terms(query);
    if terms.is_empty() {
        return Vec::new();
    }
    let mut complete: Vec<(u32, &Document)> = Vec::new();
    let mut others = Vec::new();
    // Vectors of different models have different sizes and cannot be compared.
    let mut directions: BTreeMap<usize, Vec<f64>> = BTreeMap::new();
    for document in documents {
        let hits = hits(document, &terms);
        if hits.iter().any(|hit| hit.any()) {
            let size = document.vector.len();
            let sum = directions.entry(size).or_insert_with(|| vec![0.0; size]);
            for (total, value) in sum.iter_mut().zip(&document.vector) {
                *total += value;
            }
        }
        if hits.iter().all(|hit| hit.any()) {
            let score: u32 = hits.iter().map(|hit| hit.weight()).sum();
            complete.push((score, document));
        } else {
            others.push(document);
        }
    }
    complete.sort_by(|(a, x), (b, y)| order((*a, x.updated, &x.id), (*b, y.updated, &y.id)));
    let mut similar: Vec<(f64, &Document)> = others
        .into_iter()
        .filter_map(|document| {
            let direction = directions.get(&document.vector.len())?;
            let score = cosine(direction, &document.vector);
            (score > 0.0).then_some((score, document))
        })
        .collect();
    similar.sort_by(|(a, x), (b, y)| {
        b.total_cmp(a)
            .then_with(|| order((0, x.updated, &x.id), (0, y.updated, &y.id)))
    });
    complete
        .into_iter()
        .map(|(_, document)| document)
        .chain(similar.into_iter().map(|(_, document)| document))
        .collect()
}

/// Not a number when one of them has no length.
fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let dot = |x: &[f64], y: &[f64]| x.iter().zip(y).map(|(x, y)| x * y).sum::<f64>();
    dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()
}
