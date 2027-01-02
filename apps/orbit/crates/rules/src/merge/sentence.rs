use super::{
    diff::{self, Numbering, Outcome, Unit},
    line::pick_spelling,
};
use unicode_segmentation::UnicodeSegmentation;

/// One line with the changes of both sides, when they touch different sentences.
pub fn combine(base: &str, mine: &str, theirs: &str) -> Option<String> {
    let sides = [base, mine, theirs].map(sentences);
    let mut numbering = Numbering::default();
    let units = [0, 1, 2].map(|side: usize| {
        sides[side]
            .iter()
            .map(|sentence| numbering.number(sentence.trim()))
            .collect::<Vec<_>>()
    });
    let mut regions = diff::regions(&units, Unit::Sentence, |_, _| false);
    diff::join_moves(&mut regions, &units, &numbering.has_content, &[]);

    let mut pieces: Vec<Piece> = Vec::new();
    for region in &regions {
        let [base, mine, theirs] =
            [0, 1, 2].map(|side: usize| &sides[side][region.at[side].clone()]);
        let edited = |sentences: &[String]| Piece {
            text: sentences.concat(),
            is_edit: true,
        };
        let kept = |text: &str| Piece {
            text: text.to_owned(),
            is_edit: false,
        };
        match &region.outcome {
            Outcome::Unchanged => pieces.extend(
                base.iter()
                    .zip(mine)
                    .zip(theirs)
                    .map(|((base, mine), theirs)| kept(pick_spelling(base, mine, theirs).0)),
            ),
            Outcome::Mine => pieces.push(edited(mine)),
            Outcome::Theirs => pieces.push(edited(theirs)),
            Outcome::Same => pieces.push(edited(mine.min(theirs))),
            Outcome::Deleted(by) => pieces.extend(
                base.iter()
                    .zip(by)
                    .filter(|(_, by)| by.is_none())
                    .map(|(sentence, _)| kept(sentence)),
            ),
            Outcome::Union | Outcome::Conflict => return None,
        }
    }
    pieces.retain(|piece| !piece.text.is_empty());
    let text: String = pieces.iter().map(|piece| piece.text.as_str()).collect();
    let is_new = text != mine && text != theirs && !text.trim().is_empty();
    (is_new && seams_hold(&pieces, &text)).then_some(text)
}

struct Piece {
    text: String,
    is_edit: bool,
}

/// Two edits that touch without a space would read as one word that nobody wrote, and a mark at
/// the start of a piece would change the letter before it.
fn seams_hold(pieces: &[Piece], text: &str) -> bool {
    let glued = pieces.windows(2).any(|pair| {
        pair[0].is_edit
            && pair[1].is_edit
            && !pair[0].text.ends_with(char::is_whitespace)
            && !pair[1].text.starts_with(char::is_whitespace)
    });
    let letters = |text: &str| text.graphemes(true).count();
    !glued
        && letters(text)
            == pieces
                .iter()
                .map(|piece| letters(&piece.text))
                .sum::<usize>()
}

/// Each sentence starts with the space that separates it from the one before, so that a sentence
/// added after an edited one keeps its space.
fn sentences(line: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut space = String::new();
    let mut continues = false;
    for part in line.split_sentence_bounds() {
        let body = part.trim_end();
        if !body.is_empty() {
            let text = std::mem::take(&mut space) + body;
            match out.last_mut() {
                Some(previous) if continues => previous.push_str(&text),
                _ => out.push(text),
            }
            continues = ends_with_abbreviation(body);
        }
        space.push_str(&part[body.len()..]);
    }
    if !space.is_empty() {
        out.push(space);
    }
    out
}

/// `2026. 3. 5.`, `1.`, `Dr.` and `p.m.` do not end a sentence.
fn ends_with_abbreviation(body: &str) -> bool {
    let Some(head) = body.strip_suffix('.') else {
        return false;
    };
    let word = head.rsplit(char::is_whitespace).next().unwrap_or(head);
    head.ends_with(char::is_numeric)
        || (word.len() <= 4 && word.is_ascii() && word.ends_with(|c: char| c.is_ascii_alphabetic()))
}
