//! diff3 over numbered units. Equal numbers are equal units, either lines or sentences.

use super::Origin;
use similar::{Algorithm, DiffOp, capture_diff_slices};
use std::{collections::HashMap, ops::Range};
use unicode_normalization::UnicodeNormalization;

pub type Units = [Vec<u32>; 3];

const BASE: usize = 0;
const MINE: usize = 1;
const THEIRS: usize = 2;

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Unchanged,
    Mine,
    Theirs,
    /// Both made the same change.
    Same,
    /// Both only deleted. For each unit of the base: who deleted it, or nobody.
    Deleted(Vec<Option<Origin>>),
    /// Both inserted here and both insertions stay.
    Union,
    Conflict,
}

#[derive(Debug, Clone)]
pub struct Region {
    /// The ranges in the base, in mine and in theirs.
    pub at: [Range<usize>; 3],
    pub outcome: Outcome,
}

impl Region {
    pub fn one_each(&self) -> bool {
        self.at.iter().all(|range| range.len() == 1)
    }
}

#[derive(Debug, Clone)]
struct Hunk {
    side: usize,
    base: Range<usize>,
    new: Range<usize>,
}

/// Gives equal keys equal numbers and remembers which units hold a letter or digit.
#[derive(Default)]
pub struct Numbering {
    numbers: HashMap<String, u32>,
    pub has_content: Vec<bool>,
}

impl Numbering {
    pub fn number(&mut self, key: &str) -> u32 {
        let key: String = key.nfc().collect();
        let next = self.has_content.len() as u32;
        let has_content = key.contains(char::is_alphanumeric);
        *self.numbers.entry(key).or_insert_with(|| {
            self.has_content.push(has_content);
            next
        })
    }
}

fn hunks(side: usize, base: &[u32], new: &[u32]) -> Vec<Hunk> {
    let mut out: Vec<Hunk> = Vec::new();
    for op in capture_diff_slices(Algorithm::Histogram, base, new) {
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        let (base, new) = (op.old_range(), op.new_range());
        match out.last_mut() {
            Some(last) if last.base.end == base.start && last.new.end == new.start => {
                last.base.end = base.end;
                last.new.end = new.end;
            }
            _ => out.push(Hunk { side, base, new }),
        }
    }
    out
}

/// What counts as the same place, apart from ranges that overlap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Unit {
    Line,
    /// A sentence added right where the other side deleted one would be left as a fragment.
    Sentence,
}

fn same_place(a: &Hunk, b: &Hunk, unit: Unit) -> bool {
    if a.side == b.side {
        return false;
    }
    let (insertion, other) = match (a.base.is_empty(), b.base.is_empty()) {
        (true, true) => return a.base.start == b.base.start,
        (false, false) => return a.base.start < b.base.end && b.base.start < a.base.end,
        (true, false) => (a, b),
        (false, true) => (b, a),
    };
    let at = insertion.base.start;
    let touches = at == other.base.start || at == other.base.end;
    let also_inserts = other.new.len() > other.base.len();
    (other.base.start < at && at < other.base.end)
        || (touches && (also_inserts || (unit == Unit::Sentence && other.new.is_empty())))
}

/// `may_union` says whether two insertions at one place, given as ranges of mine and theirs, can
/// both stay.
pub fn regions(
    units: &Units,
    unit: Unit,
    may_union: impl Fn(Range<usize>, Range<usize>) -> bool,
) -> Vec<Region> {
    let mut all = hunks(MINE, &units[BASE], &units[MINE]);
    all.extend(hunks(THEIRS, &units[BASE], &units[THEIRS]));
    all.sort_by_key(|hunk| (hunk.base.start, hunk.base.end, hunk.side));
    let mut clusters: Vec<Vec<Hunk>> = Vec::new();
    for hunk in all {
        match clusters.last_mut() {
            Some(cluster) if cluster.iter().any(|other| same_place(other, &hunk, unit)) => {
                cluster.push(hunk)
            }
            _ => clusters.push(vec![hunk]),
        }
    }

    let mut at = [0; 3];
    let mut out = Vec::new();
    for cluster in clusters {
        let start = cluster
            .iter()
            .map(|h| h.base.start)
            .min()
            .unwrap_or(at[BASE]);
        let end = cluster.iter().map(|h| h.base.end).max().unwrap_or(at[BASE]);
        push_unchanged(&mut out, &mut at, start);
        let mut next = [end, at[MINE] + end - start, at[THEIRS] + end - start];
        for hunk in &cluster {
            next[hunk.side] = next[hunk.side] + hunk.new.len() - hunk.base.len();
        }
        let ranges = [0, 1, 2].map(|side| at[side]..next[side]);
        let outcome = outcome(units, &cluster, &ranges, &may_union);
        out.push(Region {
            at: ranges,
            outcome,
        });
        at = next;
    }
    push_unchanged(&mut out, &mut at, units[BASE].len());
    out
}

fn push_unchanged(out: &mut Vec<Region>, at: &mut [usize; 3], until: usize) {
    let length = until - at[BASE];
    if length > 0 {
        let ranges = at.map(|start| start..start + length);
        *at = at.map(|start| start + length);
        out.push(Region {
            at: ranges,
            outcome: Outcome::Unchanged,
        });
    }
}

fn outcome(
    units: &Units,
    cluster: &[Hunk],
    at: &[Range<usize>; 3],
    may_union: &impl Fn(Range<usize>, Range<usize>) -> bool,
) -> Outcome {
    let changed = |side| cluster.iter().any(|hunk| hunk.side == side);
    if !changed(THEIRS) {
        return Outcome::Mine;
    }
    if !changed(MINE) {
        return Outcome::Theirs;
    }
    if units[MINE][at[MINE].clone()] == units[THEIRS][at[THEIRS].clone()] {
        return Outcome::Same;
    }
    if cluster.iter().all(|hunk| hunk.new.is_empty()) {
        let deleted = |side, unit| {
            cluster
                .iter()
                .any(|hunk| hunk.side == side && hunk.base.contains(&unit))
        };
        let by = at[BASE]
            .clone()
            .map(|unit| match (deleted(MINE, unit), deleted(THEIRS, unit)) {
                (true, true) => Some(Origin::Both),
                (true, false) => Some(Origin::Mine),
                (false, true) => Some(Origin::Theirs),
                (false, false) => None,
            });
        return Outcome::Deleted(by.collect());
    }
    if at[BASE].is_empty() && may_union(at[MINE].clone(), at[THEIRS].clone()) {
        return Outcome::Union;
    }
    Outcome::Conflict
}

/// What a region leaves when its conflict, if it is one, is answered with `side`.
fn result(region: &Region, side: usize, units: &Units) -> Vec<u32> {
    let of = |side: usize| &units[side][region.at[side].clone()];
    match &region.outcome {
        Outcome::Unchanged => of(BASE).to_vec(),
        Outcome::Mine | Outcome::Same => of(MINE).to_vec(),
        Outcome::Theirs => of(THEIRS).to_vec(),
        Outcome::Deleted(by) => of(BASE)
            .iter()
            .zip(by)
            .filter(|(_, by)| by.is_none())
            .map(|(unit, _)| *unit)
            .collect(),
        Outcome::Union => [of(MINE), of(THEIRS)].concat(),
        Outcome::Conflict => of(side).to_vec(),
    }
}

/// diff3 sees a moved unit as a deletion and an insertion. Separate decisions about the two ends
/// can duplicate, revive or lose it, so the ends become one conflict.
pub fn join_moves(regions: &mut Vec<Region>, units: &Units, has_content: &[bool]) {
    while join_split_moves(regions, units, has_content) {}
}

fn join_split_moves(regions: &mut Vec<Region>, units: &Units, has_content: &[bool]) -> bool {
    // How often each unit is in the base, mine, theirs, and in the result for either answer.
    let mut counts = vec![[0usize; 5]; has_content.len()];
    for (slot, side) in units.iter().enumerate() {
        for unit in side {
            counts[*unit as usize][slot] += 1;
        }
    }
    for region in regions.iter() {
        for side in [MINE, THEIRS] {
            for unit in result(region, side, units) {
                counts[unit as usize][side + 2] += 1;
            }
        }
    }
    let is_broken = |unit: u32| {
        let [base, mine, theirs, picked_mine, picked_theirs] = counts[unit as usize];
        has_content[unit as usize]
            && [picked_mine, picked_theirs].into_iter().any(|count| {
                count > mine.max(theirs)
                    || (mine == base && count > theirs)
                    || (theirs == base && count > mine)
                    || (mine >= base && theirs >= base && count < mine.min(theirs))
            })
    };
    let mut spans: HashMap<u32, (usize, usize)> = HashMap::new();
    for (index, region) in regions.iter().enumerate() {
        if region.outcome == Outcome::Unchanged {
            continue;
        }
        for (side, range) in region.at.iter().enumerate() {
            for unit in &units[side][range.clone()] {
                if is_broken(*unit) {
                    spans.entry(*unit).or_insert((index, index)).1 = index;
                }
            }
        }
    }
    join(regions, spans.into_values().collect())
}

/// Turns each span of regions into one conflict. Returns whether anything changed.
pub fn join(regions: &mut Vec<Region>, mut spans: Vec<(usize, usize)>) -> bool {
    spans.retain(|(first, last)| first < last);
    spans.sort_unstable();
    let mut joined: Vec<(usize, usize)> = Vec::new();
    for (first, last) in spans {
        match joined.last_mut() {
            Some(previous) if first <= previous.1 => previous.1 = previous.1.max(last),
            _ => joined.push((first, last)),
        }
    }
    for (first, last) in joined.iter().rev() {
        let at = [0, 1, 2].map(|side| regions[*first].at[side].start..regions[*last].at[side].end);
        regions.splice(
            first..=last,
            [Region {
                at,
                outcome: Outcome::Conflict,
            }],
        );
    }
    !joined.is_empty()
}
