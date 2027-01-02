use super::{
    Change, Notice, Origin, Segment,
    diff::{self, Numbering, Outcome, Region, Unit, Units},
    sentence,
};
use crate::search::{normalize, words};
use std::{collections::HashMap, ops::Range};

/// Merges lines. The sides are the base, mine and theirs.
pub fn merge(sides: &[Vec<String>; 3]) -> Vec<Segment> {
    let mut numbering = Numbering::default();
    let units = [0, 1, 2].map(|side: usize| {
        sides[side]
            .iter()
            .map(|line| numbering.number(line.trim_end()))
            .collect::<Vec<_>>()
    });
    let may_union = |mine: Range<usize>, theirs: Range<usize>| {
        are_separate_items(&sides[1][mine], &sides[2][theirs])
    };
    let mut regions: Vec<Region> = diff::regions(&units, Unit::Line, may_union)
        .into_iter()
        .flat_map(|region| split_by_line(region, &units))
        .collect();
    let edited_moves = edited_moves(&regions, &units, sides, &numbering.has_content);
    diff::join(&mut regions, edited_moves);
    diff::join_moves(&mut regions, &units, &numbering.has_content);

    let mut out = Output::default();
    for region in &regions {
        out.push(region, sides);
    }
    out.segments
}

/// A conflict with the same number of lines on all sides is decided line by line.
fn split_by_line(region: Region, units: &Units) -> Vec<Region> {
    let [base, mine, theirs] = &region.at;
    if region.outcome != Outcome::Conflict || base.len() != mine.len() || base.len() != theirs.len()
    {
        return vec![region];
    }
    (0..base.len())
        .map(|offset| {
            let at = [0, 1, 2].map(|side: usize| {
                let line = region.at[side].start + offset;
                line..line + 1
            });
            let [base, mine, theirs] = [0, 1, 2].map(|side: usize| units[side][at[side].start]);
            let outcome = match (mine == base, theirs == base) {
                (true, true) => Outcome::Unchanged,
                (false, true) => Outcome::Mine,
                (true, false) => Outcome::Theirs,
                (false, false) if mine == theirs => Outcome::Same,
                (false, false) => Outcome::Conflict,
            };
            Region { at, outcome }
        })
        .collect()
}

/// Finds lines that one side moved and reworded while the other side changed or deleted them.
/// The two ends are one decision: answering only one of them keeps both versions of the line.
fn edited_moves(
    regions: &[Region],
    units: &Units,
    sides: &[Vec<String>; 3],
    has_content: &[bool],
) -> Vec<(usize, usize)> {
    let counts = [0, 1, 2].map(|side: usize| {
        let mut counts: HashMap<u32, usize> = HashMap::new();
        for unit in &units[side] {
            *counts.entry(*unit).or_default() += 1;
        }
        counts
    });
    let count = |side: usize, unit: u32| counts[side].get(&unit).copied().unwrap_or(0);
    let lines_where = |side: usize, wanted: &dyn Fn(u32) -> bool| {
        let mut found: Vec<(usize, Vec<String>)> = Vec::new();
        for (index, region) in regions.iter().enumerate() {
            for line in region.at[side].clone() {
                let unit = units[side][line];
                if region.outcome != Outcome::Unchanged
                    && has_content[unit as usize]
                    && wanted(unit)
                {
                    found.push((index, sorted_words(&sides[side][line])));
                }
            }
        }
        found
    };
    let gone = lines_where(0, &|unit| {
        count(1, unit) < count(0, unit) && count(2, unit) < count(0, unit)
    });
    let mut spans = Vec::new();
    for side in [1, 2] {
        let added = lines_where(side, &|unit| count(side, unit) > count(0, unit));
        for (from, old) in &gone {
            for (to, new) in &added {
                let same_on_both_sides = [from, to]
                    .iter()
                    .all(|i| regions[**i].outcome == Outcome::Same);
                if from != to && !same_on_both_sides && are_alike(old, new) {
                    spans.push((*from.min(to), *from.max(to)));
                }
            }
        }
    }
    spans
}

fn sorted_words(line: &str) -> Vec<String> {
    let mut out: Vec<String> = words(&normalize(line)).map(str::to_owned).collect();
    out.sort_unstable();
    out
}

/// At least three of five words are shared.
fn are_alike(a: &[String], b: &[String]) -> bool {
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
    shared > 0 && 2 * shared * 5 >= 3 * (a.len() + b.len())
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
    let text = ["[ ] ", "[x] ", "[X] "]
        .into_iter()
        .find_map(|checkbox| text.strip_prefix(checkbox))
        .unwrap_or(text);
    text.contains(char::is_alphanumeric)
        .then(|| (head.to_owned(), normalize(text)))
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
                    .then(|| sentence::combine(&base[0], &mine[0], &theirs[0]))
                    .flatten(),
            }),
        }
    }

    /// The line says the same on all sides, but spaces at its end or the encoding of its letters
    /// may differ.
    fn unchanged(&mut self, base: &String, mine: &String, theirs: &String) {
        let (line, origin) = pick_spelling(base, mine, theirs);
        match origin {
            Some(origin) => self.changed(
                origin,
                std::slice::from_ref(base),
                std::slice::from_ref(line),
            ),
            None => self.agreed().0.push(line.clone()),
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
            before: before.join("\n"),
            after: after.join("\n"),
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
