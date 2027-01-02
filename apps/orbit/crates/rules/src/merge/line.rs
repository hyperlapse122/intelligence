use super::{
    Change, Notice, Origin, Segment,
    diff::{self, EditedMove, Numbering, Outcome, Region, Unit, Units},
    ending::Line,
    sentence,
};
use crate::search::{normalize, words};
use std::{cmp::Ordering, collections::HashMap, ops::Range, slice};

/// Merges lines. The sides are the base, mine and theirs. `None` means that only the complete
/// drafts can be offered.
pub fn merge(sides: &[Vec<Line>; 3]) -> Option<Vec<Segment>> {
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
    let has_content = &numbering.has_content;
    // Lines that moved unchanged are known, so they come first. Rules about words only decide where
    // no choice is open yet, and what they join can show another unclear line.
    diff::join_moves(&mut regions, &units, has_content, &[]);
    if diff::has_unclear_move(&regions, &units, has_content) {
        return None;
    }
    let moves = edited_moves(&units, sides, has_content, Look::is_like)?;
    diff::join_moves(&mut regions, &units, has_content, &moves);
    if diff::has_unclear_move(&regions, &units, has_content) {
        return None;
    }

    let mut out = Output::default();
    for region in &regions {
        out.push(region, sides);
    }
    Some(out.segments)
}

fn number(sides: &[Vec<Line>; 3], numbering: &mut Numbering, key: fn(&str) -> &str) -> Units {
    [0, 1, 2].map(|side: usize| {
        let lines = sides[side].iter();
        lines
            .map(|line| numbering.number(key(&line.text)))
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

/// More comparisons than this take too long while a person types. Only drafts that were rewritten
/// from end to end need them.
const MOST_COMPARISONS: usize = 250_000;

/// Lines that one side probably moved and reworded: gone in one place, added in another. `None`
/// when that takes more than [`MOST_COMPARISONS`].
fn edited_moves(
    units: &Units,
    sides: &[Vec<Line>; 3],
    has_content: &[bool],
    mut is_like: impl FnMut(&Look, &Look) -> bool,
) -> Option<Vec<EditedMove>> {
    let counts = diff::counts(units, has_content.len());
    let mut names = HashMap::new();
    // The lines of `side` that `other` has less often.
    let mut more_often = |side: usize, other: usize| -> Vec<(usize, Look)> {
        let lines = units[side].iter().map(|unit| *unit as usize).enumerate();
        lines
            .filter(|(_, unit)| has_content[*unit])
            .filter(|(_, unit)| counts[side][*unit] > counts[other][*unit])
            .map(|(line, _)| (line, Look::of(&sides[side][line].text, &mut names)))
            .collect()
    };
    let looks = [1, 2].map(|side| (side, more_often(0, side), more_often(side, 0)));
    let comparisons = looks.iter().map(|(_, gone, new)| gone.len() * new.len());
    if comparisons.sum::<usize>() > MOST_COMPARISONS {
        return None;
    }
    let mut moves = Vec::new();
    for (side, gone, new) in &looks {
        for (to, new) in new {
            let alike = gone.iter().filter(|(_, old)| is_like(old, new));
            let alike: Vec<_> = alike
                .map(|(from, old)| (*from, shared(&old.words, &new.words)))
                .collect();
            let most = alike.iter().map(|(_, shared)| *shared).max();
            moves.extend(alike.into_iter().map(|(from, shared)| EditedMove {
                side: *side,
                from,
                to: *to,
                is_closest: Some(shared) == most,
            }));
        }
    }
    Some(moves)
}

/// What two versions of one line have in common. Equal numbers are equal texts.
struct Look {
    /// Sorted.
    words: Vec<u32>,
    /// The line without its numbers, when it has one.
    shape: Option<u32>,
    /// What stands before a colon.
    field: Option<u32>,
    /// The first word of a short line.
    start: Option<u32>,
}

impl Look {
    const SHORT: usize = 4;

    fn of(line: &str, names: &mut HashMap<String, u32>) -> Self {
        let text = item(line).map_or_else(
            || normalize(without_checkbox(line.trim())),
            |(_, text)| text,
        );
        let mut name = |text: &str| {
            let next = names.len() as u32;
            *names.entry(text.to_owned()).or_insert(next)
        };
        let has_letter = |text: &&str| text.contains(char::is_alphabetic);
        let in_order: Vec<&str> = words(&text).collect();
        let start = in_order.iter().copied().find(has_letter);
        let field = text.split_once(':').map(|(field, _)| field.trim());
        let mut words: Vec<u32> = in_order.iter().map(|word| name(word)).collect();
        words.sort_unstable();
        Self {
            shape: text
                .contains(char::is_numeric)
                .then(|| name(&text.replace(char::is_numeric, ""))),
            field: field.filter(has_letter).map(&mut name),
            start: start
                .filter(|_| in_order.len() <= Self::SHORT)
                .map(&mut name),
            words,
        }
    }

    fn is_like(&self, other: &Self) -> bool {
        let same = |a: Option<u32>, b: Option<u32>| a.is_some() && a == b;
        same(self.shape, other.shape)
            || same(self.field, other.field)
            || same(self.start, other.start)
            || share_most(&self.words, &other.words)
    }
}

/// At least three of five words are shared.
fn share_most(a: &[u32], b: &[u32]) -> bool {
    2 * shared(a, b) * 5 >= 3 * (a.len() + b.len())
}

/// How many words are in both sorted lists.
fn shared(a: &[u32], b: &[u32]) -> usize {
    let (mut i, mut j, mut shared) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            Ordering::Less => i += 1,
            Ordering::Greater => j += 1,
            Ordering::Equal => {
                shared += 1;
                i += 1;
                j += 1;
            }
        }
    }
    shared
}

/// New list items of both sides can stay when no word suggests that they are the same item.
fn are_separate_items(mine: &[Line], theirs: &[Line]) -> bool {
    let items = |lines: &[Line]| {
        lines
            .iter()
            .map(|line| item(&line.text))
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
fn combine([base, mine, theirs]: [&Line; 3]) -> Option<String> {
    let text = sentence::combine(&base.text, &mine.text, &theirs.text)?;
    Some(base.merged(&text, [base, mine, theirs].map(Some)))
}

fn shown(lines: &[Line]) -> String {
    let lines: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
    lines.join("\n")
}

fn without_checkbox(text: &str) -> &str {
    let boxes = ["[ ] ", "[x] ", "[X] "];
    let found = boxes.into_iter().find_map(|open| text.strip_prefix(open));
    found.unwrap_or(text)
}

/// The line in the place of line `at` of `own`. In a place where the number of lines changed, only
/// the last one is known: the same text follows it.
fn in_place<'a>(lines: &'a [Line], own: &[Line], at: usize) -> Option<&'a Line> {
    if lines.len() == own.len() {
        lines.get(at)
    } else {
        lines.last().filter(|_| at + 1 == own.len())
    }
}

#[derive(Default)]
struct Output {
    segments: Vec<Segment>,
}

impl Output {
    fn push(&mut self, region: &Region, sides: &[Vec<Line>; 3]) {
        let [base, mine, theirs] =
            [0, 1, 2].map(|side: usize| &sides[side][region.at[side].clone()]);
        let same_place =
            |own: &[Line], at: usize| [base, mine, theirs].map(|lines| in_place(lines, own, at));
        let merged = |own: &[Line]| -> Vec<String> {
            let lines = own.iter().enumerate();
            lines
                .map(|(at, line)| line.merged(&line.text, same_place(own, at)))
                .collect()
        };
        let as_written = |own: &[Line]| -> Vec<String> {
            let lines = own.iter().enumerate();
            lines
                .map(|(at, line)| line.as_written(same_place(own, at)))
                .collect()
        };
        match &region.outcome {
            Outcome::Unchanged => {
                for (at, line) in base.iter().enumerate() {
                    self.unchanged(line, &mine[at], &theirs[at]);
                }
            }
            Outcome::Mine => self.changed(Origin::Mine, base, mine, merged(mine)),
            Outcome::Theirs => self.changed(Origin::Theirs, base, theirs, merged(theirs)),
            Outcome::Same => {
                let same = mine.min(theirs);
                self.changed(Origin::Both, base, same, merged(same));
            }
            Outcome::Deleted(by) => {
                let mut at = 0;
                for run in by.chunk_by(|a, b| a == b) {
                    let lines = &base[at..at + run.len()];
                    match run[0] {
                        Some(origin) => self.changed(origin, lines, &[], Vec::new()),
                        None => {
                            let lines = lines.iter().map(|line| line.as_written([None; 3]));
                            self.agreed().0.extend(lines);
                        }
                    }
                    at += run.len();
                }
            }
            Outcome::Union => {
                let mut both = [(mine, Origin::Mine), (theirs, Origin::Theirs)];
                // Both devices must write the two insertions in the same order.
                both.sort_by_key(|(lines, _)| *lines);
                for (lines, origin) in both {
                    self.changed(origin, &[], lines, as_written(lines));
                }
            }
            Outcome::Conflict => self.segments.push(Segment::Choice {
                base: as_written(base),
                mine: as_written(mine),
                theirs: as_written(theirs),
                combined: region
                    .one_each()
                    .then(|| combine([&base[0], &mine[0], &theirs[0]]))
                    .flatten(),
            }),
        }
    }

    /// The line says the same on all sides, but its ending or the encoding of its letters may
    /// differ.
    fn unchanged(&mut self, base: &Line, mine: &Line, theirs: &Line) {
        let (text, origin) = pick_spelling(&base.text, &mine.text, &theirs.text);
        let line = base.merged(text, [base, mine, theirs].map(Some));
        let Some(origin) = origin else {
            return self.agreed().0.push(line);
        };
        let after = if origin == Origin::Theirs {
            theirs
        } else {
            mine
        };
        let [before, after] = [base, after].map(slice::from_ref);
        self.changed(origin, before, after, vec![line]);
    }

    /// `written` are the lines of `after` with their endings.
    fn changed(&mut self, origin: Origin, before: &[Line], after: &[Line], written: Vec<String>) {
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
        lines.extend(written);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::ending::split_all;

    /// A person types while the drafts are merged, so the work has to stay small for the longest
    /// drafts too. Comparing every old line with every new one would be 1,280,000 comparisons.
    #[test]
    fn a_long_draft_that_both_rewrote_takes_few_comparisons() {
        for (count, sides) in [(100, 2), (350, 2), (500, 1), (501, 1), (800, 2)] {
            let draft = |first: usize| {
                let lines = (first..first + count).map(|number| format!("{number}"));
                lines.collect::<Vec<_>>().join("\n")
            };
            let theirs = if sides == 2 { 5_000 } else { 1_000 };
            let drafts = [draft(1_000), draft(3_000), draft(theirs)];
            let lines = split_all(drafts.each_ref().map(String::as_str));
            let mut numbering = Numbering::default();
            let units = number(&lines, &mut numbering, str::trim_end);
            let mut comparisons = 0;
            let moves = edited_moves(&units, &lines, &numbering.has_content, |a, b| {
                comparisons += 1;
                a.is_like(b)
            });
            let needed = sides * count * count;
            assert_eq!(moves.is_some(), needed <= MOST_COMPARISONS);
            assert_eq!(comparisons, moves.map_or(0, |_| needed));
            assert!(merge(&lines).is_none_or(|_| needed <= MOST_COMPARISONS));
        }
    }
}
