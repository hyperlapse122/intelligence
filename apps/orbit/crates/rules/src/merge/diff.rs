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

/// Gives equal keys equal numbers and remembers which units are more than white space.
#[derive(Default)]
pub struct Numbering {
    numbers: HashMap<String, u32>,
    pub has_content: Vec<bool>,
}

impl Numbering {
    pub fn number(&mut self, key: &str) -> u32 {
        let key: String = key.nfc().collect();
        let next = self.has_content.len() as u32;
        let has_content = !key.trim().is_empty();
        *self.numbers.entry(key).or_insert_with(|| {
            self.has_content.push(has_content);
            next
        })
    }
}

fn hunks(side: usize, base: &[u32], new: &[u32]) -> Vec<Hunk> {
    capture_diff_slices(Algorithm::Histogram, base, new)
        .into_iter()
        .filter(|op| !matches!(op, DiffOp::Equal { .. }))
        .map(|op| Hunk {
            side,
            base: op.old_range(),
            new: op.new_range(),
        })
        .collect()
}

/// What counts as the same place, apart from ranges that overlap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Unit {
    Line,
    /// A sentence added right where the other side deleted one would be left as a fragment.
    Sentence,
}

/// `a` does not start after `b`.
fn same_place(a: &Hunk, b: &Hunk, unit: Unit) -> bool {
    if a.side == b.side {
        return false;
    }
    let (insertion, other) = match (a.base.is_empty(), b.base.is_empty()) {
        (true, true) => return a.base.start == b.base.start,
        (false, false) => return b.base.start < a.base.end,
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
    out.push(Region {
        at: at.map(|start| start..start + length),
        outcome: Outcome::Unchanged,
    });
    *at = at.map(|start| start + length);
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

/// A line of the result, as the lines of the base, mine and theirs that it is taken from.
type Source = [Option<usize>; 3];

/// What a region leaves when its conflict, if it is one, is answered with `side`.
fn result(region: &Region, side: usize) -> Vec<Source> {
    let [base, mine, theirs] = region.at.clone();
    let of = |sides: &[usize]| -> Vec<Source> {
        let length = region.at[sides[0]].len();
        let line = |offset| {
            let mut source = [None; 3];
            for side in sides {
                source[*side] = Some(region.at[*side].start + offset);
            }
            source
        };
        (0..length).map(line).collect()
    };
    match &region.outcome {
        Outcome::Unchanged => of(&[BASE, MINE, THEIRS]),
        Outcome::Mine => of(&[MINE]),
        Outcome::Same => of(&[MINE, THEIRS]),
        Outcome::Theirs => of(&[THEIRS]),
        Outcome::Deleted(by) => {
            let (mut mine, mut theirs) = (mine, theirs);
            let mut left = Vec::new();
            for (line, by) in base.zip(by) {
                // A side that kept the line has it at the next place.
                let in_mine = matches!(by, None | Some(Origin::Theirs)).then(|| mine.next());
                let in_theirs = matches!(by, None | Some(Origin::Mine)).then(|| theirs.next());
                if by.is_none() {
                    left.push([Some(line), in_mine.flatten(), in_theirs.flatten()]);
                }
            }
            left
        }
        Outcome::Union => [of(&[MINE]), of(&[THEIRS])].concat(),
        Outcome::Conflict => of(&[side]),
    }
}

/// The region of each unit of the base, mine and theirs.
fn regions_of(regions: &[Region]) -> [Vec<usize>; 3] {
    [BASE, MINE, THEIRS].map(|side| {
        let all = regions.iter().enumerate();
        all.flat_map(|(index, region)| region.at[side].clone().map(move |_| index))
            .collect()
    })
}

/// A unit of the base that one side took from its place and added elsewhere with other words.
pub struct EditedMove {
    pub side: usize,
    /// The unit in the base.
    pub from: usize,
    /// The unit on `side`.
    pub to: usize,
    /// No other unit that left the base is more like the new one.
    pub is_closest: bool,
}

impl EditedMove {
    /// The regions of the two ends, when answering only one of them would keep both versions of
    /// the unit. Two ends that nobody is asked about can stay apart.
    fn split(&self, regions: &[Region], region_of: &[Vec<usize>; 3]) -> Option<(usize, usize)> {
        let (gone, added) = (region_of[BASE][self.from], region_of[self.side][self.to]);
        let (own, origin) = match self.side {
            MINE => (Outcome::Mine, Origin::Mine),
            _ => (Outcome::Theirs, Origin::Theirs),
        };
        let only_this_side_removed = match &regions[gone].outcome {
            Outcome::Deleted(by) => by[self.from - regions[gone].at[BASE].start] == Some(origin),
            outcome => *outcome == own,
        };
        let is_safe = match &regions[added].outcome {
            Outcome::Union => only_this_side_removed,
            Outcome::Same => regions[gone].outcome == Outcome::Same,
            outcome => *outcome == own && only_this_side_removed,
        };
        (!is_safe).then_some((gone.min(added), gone.max(added)))
    }
}

/// diff3 sees a moved unit as a deletion and an insertion. Separate decisions about the two ends
/// can duplicate, revive or lose it, or undo the order that one side made, so everything between
/// the ends becomes one conflict.
pub fn join_moves(
    regions: &mut Vec<Region>,
    units: &Units,
    has_content: &[bool],
    edited: &[EditedMove],
) {
    loop {
        let region_of = regions_of(regions);
        let mut spans = miscounted(regions, units, has_content);
        spans.extend(contradicted_orders(
            regions,
            &region_of,
            units,
            has_content,
            edited,
        ));
        let split = |edited: &EditedMove| edited.split(regions, &region_of);
        spans.extend(edited.iter().filter_map(split));
        if !join(regions, spans) {
            return;
        }
    }
}

/// How often each unit is in the base, mine and theirs.
pub fn counts(units: &Units, size: usize) -> [Vec<usize>; 3] {
    [BASE, MINE, THEIRS].map(|side| {
        let mut counts = vec![0; size];
        for unit in &units[side] {
            counts[*unit as usize] += 1;
        }
        counts
    })
}

/// Whether a side took a unit out of a conflict without a replacement there, and has a new unit
/// elsewhere. That can be the same unit in other words, and then an answer could keep both.
pub fn has_unclear_move(regions: &[Region], units: &Units, has_content: &[bool]) -> bool {
    let counts = counts(units, has_content.len());
    [(MINE, THEIRS), (THEIRS, MINE)]
        .into_iter()
        .any(|(side, other)| {
            let count = |units: &[u32], is_wanted: &dyn Fn(usize) -> bool| {
                let units = units.iter().map(|unit| *unit as usize);
                units
                    .filter(|unit| has_content[*unit] && is_wanted(*unit))
                    .count()
            };
            let is_gone = |unit: usize| counts[side][unit] < counts[BASE][unit];
            let is_new = |unit: usize| counts[BASE][unit] == 0;
            // An answer for the other side keeps what both added.
            let is_own = |unit: usize| is_new(unit) && counts[other][unit] == 0;
            let all = count(&units[side], &is_own);
            let mut conflicts = regions
                .iter()
                .filter(|region| region.outcome == Outcome::Conflict);
            conflicts.any(|region| {
                let here = &units[side][region.at[side].clone()];
                let gone = count(&units[BASE][region.at[BASE].clone()], &is_gone);
                gone > count(here, &is_new) && all > count(here, &is_own)
            })
        })
}

/// The regions of each unit that an answer, or the merge itself, could leave too often or not often
/// enough. In one conflict the unit is there as often as in the draft of the chosen side.
fn miscounted(regions: &[Region], units: &Units, has_content: &[bool]) -> Vec<(usize, usize)> {
    let [base, mine, theirs] = counts(units, has_content.len());
    // How often each unit is in the result: at least and at most, whatever the answer to each
    // conflict is.
    let mut left_of = vec![[0usize; 2]; has_content.len()];
    for region in regions {
        let mut left: HashMap<u32, [usize; 2]> = HashMap::new();
        for side in [MINE, THEIRS] {
            for source in result(region, side) {
                let unit = (0..3).find_map(|side| Some(units[side][source[side]?]));
                left.entry(unit.unwrap_or_default()).or_default()[side - 1] += 1;
            }
        }
        for (unit, [mine, theirs]) in left {
            left_of[unit as usize][0] += mine.min(theirs);
            left_of[unit as usize][1] += mine.max(theirs);
        }
    }
    let is_broken = |unit: u32| {
        let unit = unit as usize;
        let allowed = match (base[unit], mine[unit], theirs[unit]) {
            // Only one side changed the number.
            (base, mine, theirs) if mine == base => [theirs; 2],
            (base, mine, theirs) if theirs == base => [mine; 2],
            (_, mine, theirs) => [mine.min(theirs), mine.max(theirs)],
        };
        let [least, most] = left_of[unit];
        has_content[unit] && (least < allowed[0] || most > allowed[1])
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
    spans.into_values().collect()
}

/// Two lines that one side put in a new order and that the result has in the old one.
fn contradicted_orders(
    regions: &[Region],
    region_of: &[Vec<usize>; 3],
    units: &Units,
    has_content: &[bool],
    edited: &[EditedMove],
) -> Vec<(usize, usize)> {
    let places = [MINE, THEIRS].map(|side| places(regions, units, side, has_content, edited));
    let is_reordered = |places: &Vec<Option<usize>>| !places.iter().flatten().is_sorted();
    if !places.iter().all(is_reordered) {
        return Vec::new();
    }
    // The first and the last region that a line of the base is in, on any side.
    let reach: Vec<(usize, usize)> = (0..units[BASE].len())
        .map(|line| {
            let own = region_of[BASE][line];
            let moved = [MINE, THEIRS]
                .into_iter()
                .filter_map(|side| Some(region_of[side][places[side - 1][line]?]));
            moved.fold((own, own), |(first, last), region| {
                (first.min(region), last.max(region))
            })
        })
        .collect();
    let mut spans = Vec::new();
    for answer in [MINE, THEIRS] {
        // Where the lines of mine and theirs are in the result, and in which region.
        let mut found = [MINE, THEIRS].map(|side| vec![None; units[side].len()]);
        let left = regions.iter().enumerate().flat_map(|(region, is)| {
            let sources = result(is, answer).into_iter();
            sources.map(move |source| (source, region))
        });
        for (place, (source, region)) in left.enumerate() {
            for side in [MINE, THEIRS] {
                if let Some(line) = source[side] {
                    found[side - 1][line] = Some((place, region));
                }
            }
        }
        // The line that `side` placed, or else the same line of the other side.
        let find = |side: usize, line: usize| {
            let [own, other] =
                [side, MINE + THEIRS - side].map(|side| found[side - 1][places[side - 1][line]?]);
            own.or(other)
        };
        let is_contradicted = |side: usize, a: usize, b: usize| {
            let (Some((at_a, in_a)), Some((at_b, in_b))) = (find(side, a), find(side, b)) else {
                return false;
            };
            let outcomes = [in_a, in_b].map(|region: usize| &regions[region].outcome);
            let is_asked = outcomes.contains(&&Outcome::Conflict);
            // The other device lists the lines of a union in the other order.
            let is_either = in_a == in_b && *outcomes[0] == Outcome::Union;
            (side == answer || !is_asked) && (at_a < at_b || is_either)
        };
        for side in [MINE, THEIRS] {
            let places_of = &places[side - 1];
            for (b, at_b) in places_of.iter().enumerate() {
                for (a, at_a) in places_of[..b].iter().enumerate() {
                    if at_b.is_none() || at_a <= at_b || !is_contradicted(side, a, b) {
                        continue;
                    }
                    let (first, last) = (reach[a].0.min(reach[b].0), reach[a].1.max(reach[b].1));
                    spans.push((first, last));
                }
            }
        }
    }
    spans
}

/// Where the lines of the base are on `side`. A line is found by its text when that is there
/// once, as an edited move, or by its place among as many changed lines.
fn places(
    regions: &[Region],
    units: &Units,
    side: usize,
    has_content: &[bool],
    edited: &[EditedMove],
) -> Vec<Option<usize>> {
    let only = |side: usize| {
        let mut count = vec![0usize; has_content.len()];
        let mut place = vec![0usize; has_content.len()];
        for (line, unit) in units[side].iter().enumerate() {
            count[*unit as usize] += 1;
            place[*unit as usize] = line;
        }
        (count, place)
    };
    let (in_base, _) = only(BASE);
    let (on_side, place) = only(side);
    let mut moved = vec![None; units[BASE].len()];
    for edited in edited.iter().rev() {
        if edited.side == side && edited.is_closest {
            moved[edited.from] = Some(edited.to);
        }
    }
    let mut out = Vec::new();
    for region in regions {
        let is_aligned = region.at[BASE].len() == region.at[side].len();
        for line in region.at[BASE].clone() {
            let unit = units[BASE][line] as usize;
            let aligned = region.at[side].start + line - region.at[BASE].start;
            out.push(match (in_base[unit], on_side[unit]) {
                (1, 1) if has_content[unit] => Some(place[unit]),
                (1, 0) => moved[line].or(is_aligned.then_some(aligned)),
                _ => None,
            });
        }
    }
    out
}

/// Turns each span of regions into one conflict. Returns whether anything changed.
fn join(regions: &mut Vec<Region>, mut spans: Vec<(usize, usize)>) -> bool {
    spans.retain(|(first, last)| first < last || regions[*first].outcome != Outcome::Conflict);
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
