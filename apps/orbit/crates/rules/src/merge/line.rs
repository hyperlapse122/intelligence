use super::{
    Change, Notice, Origin, Segment,
    diff::{self, EditedMove, Numbering, Outcome, Region, Unit, Units},
    ending, sentence,
};
use crate::search::{normalize, words};
use std::ops::Range;

/// Merges lines. The sides are the base, mine and theirs.
pub fn merge(sides: &[Vec<String>; 3]) -> Vec<Segment> {
    // Lines are aligned without the spaces at their end. Whether a line changed is decided with
    // them, because they mean something, for example a line break in Markdown.
    let mut numbering = Numbering::default();
    let units = number(sides, &mut numbering, str::trim_end);
    let exact = number(sides, &mut Numbering::default(), |line| line);
    let may_union = |mine: Range<usize>, theirs: Range<usize>| {
        are_separate_items(&sides[1][mine], &sides[2][theirs])
    };
    let mut regions: Vec<Region> = diff::regions(&units, Unit::Line, may_union)
        .into_iter()
        .flat_map(|region| decide_exactly(region, &exact))
        .collect();
    let moves = edited_moves(&units, sides, &numbering.has_content);
    diff::join_moves(&mut regions, &units, &numbering.has_content, &moves);

    let mut out = Output::default();
    for region in &regions {
        out.push(region, sides);
    }
    out.segments
}

fn number(sides: &[Vec<String>; 3], numbering: &mut Numbering, key: fn(&str) -> &str) -> Units {
    [0, 1, 2].map(|side: usize| {
        let lines = sides[side].iter();
        lines
            .map(|line| numbering.number(key(ending::text(line))))
            .collect()
    })
}

/// A line that one side changed or deleted and the other side changed only in its spaces is a
/// conflict. With the same number of lines on all sides, each line is decided for itself.
fn decide_exactly(region: Region, exact: &Units) -> Vec<Region> {
    let of = |side: usize| &exact[side][region.at[side].clone()];
    let (base, mine, theirs) = (of(0), of(1), of(2));
    let is_kept = |side: &[u32], by: &[Option<Origin>], own: Origin| {
        let kept = base
            .iter()
            .zip(by)
            .filter(|(_, by)| **by != Some(own) && **by != Some(Origin::Both));
        kept.map(|(line, _)| line).eq(side)
    };
    let holds = match &region.outcome {
        Outcome::Mine => base == theirs,
        Outcome::Theirs => base == mine,
        Outcome::Same => mine == theirs,
        Outcome::Deleted(by) => {
            is_kept(mine, by, Origin::Mine) && is_kept(theirs, by, Origin::Theirs)
        }
        Outcome::Union => true,
        Outcome::Unchanged | Outcome::Conflict => false,
    };
    if holds {
        return vec![region];
    }
    if base.len() != mine.len() || base.len() != theirs.len() {
        return vec![Region {
            outcome: Outcome::Conflict,
            ..region
        }];
    }
    (0..base.len())
        .map(|offset| Region {
            at: [0, 1, 2].map(|side: usize| {
                let line = region.at[side].start + offset;
                line..line + 1
            }),
            outcome: match (mine[offset] == base[offset], theirs[offset] == base[offset]) {
                (true, true) => Outcome::Unchanged,
                (false, true) => Outcome::Mine,
                (true, false) => Outcome::Theirs,
                (false, false) if mine[offset] == theirs[offset] => Outcome::Same,
                (false, false) => Outcome::Conflict,
            },
        })
        .collect()
}

/// Lines that one side probably moved and reworded: gone in one place, added in another.
fn edited_moves(units: &Units, sides: &[Vec<String>; 3], has_content: &[bool]) -> Vec<EditedMove> {
    let counts = [0, 1, 2].map(|side: usize| {
        let mut counts = vec![0usize; has_content.len()];
        for unit in &units[side] {
            counts[*unit as usize] += 1;
        }
        counts
    });
    // The lines of `side` that `other` has less often.
    let more_often = |side: usize, other: usize| -> Vec<(usize, Look)> {
        let lines = units[side].iter().map(|unit| *unit as usize).enumerate();
        lines
            .filter(|(_, unit)| has_content[*unit])
            .filter(|(_, unit)| counts[side][*unit] > counts[other][*unit])
            .map(|(line, _)| (line, Look::of(ending::text(&sides[side][line]))))
            .collect()
    };
    let mut moves = Vec::new();
    for side in [1, 2] {
        let gone = more_often(0, side);
        for (to, new) in more_often(side, 0) {
            let alike = gone.iter().filter(|(_, old)| old.is_like(&new));
            let alike: Vec<_> = alike
                .map(|(from, old)| (*from, shared(&old.words, &new.words)))
                .collect();
            let most = alike.iter().map(|(_, shared)| *shared).max();
            moves.extend(alike.into_iter().map(|(from, shared)| EditedMove {
                side,
                from,
                to,
                is_closest: Some(shared) == most,
            }));
        }
    }
    moves
}

/// What two versions of one line have in common.
struct Look {
    /// Sorted.
    words: Vec<String>,
    /// The line without its numbers, when it has one.
    shape: Option<String>,
    /// What stands before a colon.
    field: Option<String>,
    /// The first word of a short line.
    start: Option<String>,
}

impl Look {
    const SHORT: usize = 4;

    fn of(line: &str) -> Self {
        let text = item(line).map_or_else(
            || normalize(without_checkbox(line.trim())),
            |(_, text)| text,
        );
        let has_letter = |text: &&str| text.contains(char::is_alphabetic);
        let in_order: Vec<&str> = words(&text).collect();
        let start = in_order.iter().copied().find(has_letter);
        let field = text.split_once(':').map(|(field, _)| field.trim());
        Self {
            shape: text
                .contains(char::is_numeric)
                .then(|| text.replace(char::is_numeric, "")),
            field: field.filter(has_letter).map(str::to_owned),
            start: start
                .filter(|_| in_order.len() <= Self::SHORT)
                .map(str::to_owned),
            words: {
                let mut sorted: Vec<String> = in_order.into_iter().map(str::to_owned).collect();
                sorted.sort_unstable();
                sorted
            },
        }
    }

    fn is_like(&self, other: &Self) -> bool {
        let same = |a: &Option<String>, b: &Option<String>| a.is_some() && a == b;
        same(&self.shape, &other.shape)
            || same(&self.field, &other.field)
            || same(&self.start, &other.start)
            || share_most(&self.words, &other.words)
    }
}

/// At least three of five words are shared.
fn share_most(a: &[String], b: &[String]) -> bool {
    2 * shared(a, b) * 5 >= 3 * (a.len() + b.len())
}

/// How many words are in both sorted lists.
fn shared(a: &[String], b: &[String]) -> usize {
    let (mut i, mut j, mut shared) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                shared += 1;
                i += 1;
                j += 1;
            }
        }
    }
    shared
}

/// New list items of both sides can stay when no word suggests that they are the same item.
fn are_separate_items(mine: &[String], theirs: &[String]) -> bool {
    let items = |lines: &[String]| {
        lines
            .iter()
            .map(|line| item(line))
            .collect::<Option<Vec<_>>>()
    };
    let (Some(mine), Some(theirs)) = (items(mine), items(theirs)) else {
        return false;
    };
    let one_list = mine
        .iter()
        .chain(&theirs)
        .all(|(marker, _)| *marker == mine[0].0);
    let related = |a: &str, b: &str| {
        let extends =
            |long: &str, short: &str| long.starts_with(short) && short.chars().nth(1).is_some();
        a == b || extends(a, b) || extends(b, a)
    };
    one_list
        && !mine.iter().flat_map(|(_, text)| words(text)).any(|a| {
            theirs
                .iter()
                .flat_map(|(_, text)| words(text))
                .any(|b| related(a, b))
        })
}

/// Splits a list item into its indented marker and its normalized text.
fn item(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim_start();
    let marker = ["- ", "* ", "+ ", "• ", "· "]
        .into_iter()
        .find(|marker| trimmed.starts_with(marker))?;
    let (head, text) = line.split_at(line.len() - trimmed.len() + marker.len());
    let text = without_checkbox(text);
    text.contains(char::is_alphanumeric)
        .then(|| (head.to_owned(), normalize(text)))
}

/// Both changes in one line, when they are in different sentences.
fn combine(base: &str, mine: &str, theirs: &str) -> Option<String> {
    let text = sentence::combine(ending::text(base), ending::text(mine), ending::text(theirs))?;
    Some(ending::merge(&text, [base, mine, theirs]))
}

fn shown(lines: &[String]) -> String {
    let lines: Vec<&str> = lines.iter().map(|line| ending::text(line)).collect();
    lines.join("\n")
}

fn without_checkbox(text: &str) -> &str {
    let boxes = ["[ ] ", "[x] ", "[X] "];
    let found = boxes.into_iter().find_map(|open| text.strip_prefix(open));
    found.unwrap_or(text)
}

#[derive(Default)]
struct Output {
    segments: Vec<Segment>,
}

impl Output {
    fn push(&mut self, region: &Region, sides: &[Vec<String>; 3]) {
        let [base, mine, theirs] =
            [0, 1, 2].map(|side: usize| &sides[side][region.at[side].clone()]);
        match &region.outcome {
            Outcome::Unchanged => {
                for ((base, mine), theirs) in base.iter().zip(mine).zip(theirs) {
                    self.unchanged(base, mine, theirs);
                }
            }
            Outcome::Mine => self.changed(Origin::Mine, base, mine),
            Outcome::Theirs => self.changed(Origin::Theirs, base, theirs),
            Outcome::Same => self.changed(Origin::Both, base, mine.min(theirs)),
            Outcome::Deleted(by) => {
                let mut at = 0;
                for run in by.chunk_by(|a, b| a == b) {
                    let lines = &base[at..at + run.len()];
                    match run[0] {
                        Some(origin) => self.changed(origin, lines, &[]),
                        None => self.agreed().0.extend_from_slice(lines),
                    }
                    at += run.len();
                }
            }
            Outcome::Union => {
                let mut both = [(mine, Origin::Mine), (theirs, Origin::Theirs)];
                // Both devices must write the two insertions in the same order.
                both.sort_by_key(|(lines, _)| *lines);
                for (lines, origin) in both {
                    self.changed(origin, &[], lines);
                }
            }
            Outcome::Conflict => self.segments.push(Segment::Choice {
                base: base.to_vec(),
                mine: mine.to_vec(),
                theirs: theirs.to_vec(),
                combined: region
                    .one_each()
                    .then(|| combine(&base[0], &mine[0], &theirs[0]))
                    .flatten(),
            }),
        }
    }

    /// The line says the same on all sides, but its ending or the encoding of its letters may
    /// differ.
    fn unchanged(&mut self, base: &String, mine: &String, theirs: &String) {
        let [b, m, t] = [base, mine, theirs].map(|line| ending::text(line));
        let (text, origin) = pick_spelling(b, m, t);
        let line = ending::merge(text, [base, mine, theirs]);
        match origin {
            Some(origin) => self.changed(origin, std::slice::from_ref(base), &[line]),
            None => self.agreed().0.push(line),
        }
    }

    fn changed(&mut self, origin: Origin, before: &[String], after: &[String]) {
        let (lines, notices) = self.agreed();
        notices.push(Notice {
            origin,
            change: match (before.is_empty(), after.is_empty()) {
                (true, _) => Change::Inserted,
                (_, true) => Change::Deleted,
                _ => Change::Edited,
            },
            line: lines.len(),
            lines: after.len(),
            before: shown(before),
            after: shown(after),
        });
        lines.extend_from_slice(after);
    }

    fn agreed(&mut self) -> (&mut Vec<String>, &mut Vec<Notice>) {
        if !matches!(self.segments.last(), Some(Segment::Agreed { .. })) {
            self.segments.push(Segment::Agreed {
                lines: Vec::new(),
                notices: Vec::new(),
            });
        }
        match self.segments.last_mut() {
            Some(Segment::Agreed { lines, notices }) => (lines, notices),
            _ => unreachable!("an agreed segment was just added"),
        }
    }
}

/// Takes the spelling of the side that changed it. Without a clear winner the order of the texts
/// decides, so that both devices choose the same one.
pub fn pick_spelling<'a, T: Ord + ?Sized>(
    base: &'a T,
    mine: &'a T,
    theirs: &'a T,
) -> (&'a T, Option<Origin>) {
    if mine == theirs {
        (mine, (mine != base).then_some(Origin::Both))
    } else if mine == base || (theirs != base && theirs < mine) {
        (theirs, Some(Origin::Theirs))
    } else {
        (mine, Some(Origin::Mine))
    }
}
