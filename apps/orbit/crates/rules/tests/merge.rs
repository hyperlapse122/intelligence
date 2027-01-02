//! What holds for every merge. The single cases are in `apps/orbit/tests/vectors`.

use orbit_rules::{
    merge::{Change, Conflict, Merge, Merged, Notice, Origin, Segment, merge, resolve},
    text::{MAX_DRAFT, fits},
};
use orbit_types::{Pick, Resolution};
use proptest::{collection::vec, prelude::*, sample::select, test_runner::RngSeed};
use std::collections::BTreeSet;
use unicode_segmentation::UnicodeSegmentation;

const LINES: [&str; 18] = [
    "- 우유",
    "- 빵 2개",
    "- 계란 10개",
    "- [ ] 보고서 초안",
    "- [x] 견적 요청",
    "",
    "  ",
    "# 주간 메모",
    "회의는 3시입니다. 장소는 본관입니다.",
    "저는 참석합니다. 자료는 민수가 준비합니다. 끝나고 저녁을 먹습니다.",
    "1. 인사",
    "2. 안건",
    "계약일: 2026. 3. 5.",
    "담당 👨‍👩‍👧 🇰🇷",
    "완료!",
    "가",
    "가. 나. 다.",
    "cafe\u{301} 앞",
];

#[derive(Debug, Clone)]
enum Edit {
    Insert(usize, &'static str),
    Delete(usize),
    Replace(usize, &'static str),
    Move(usize, usize),
    Type(usize, char),
}

fn edit() -> impl Strategy<Value = Edit> {
    let at = 0..400usize;
    prop_oneof![
        (at.clone(), select(&LINES[..])).prop_map(|(at, line)| Edit::Insert(at, line)),
        at.clone().prop_map(Edit::Delete),
        (at.clone(), select(&LINES[..])).prop_map(|(at, line)| Edit::Replace(at, line)),
        (at.clone(), at.clone()).prop_map(|(from, to)| Edit::Move(from, to)),
        (at, select(vec!['가', ' ', '.', '\n', '1', '\u{301}']))
            .prop_map(|(at, c)| Edit::Type(at, c)),
    ]
}

fn apply(text: &str, edits: &[Edit]) -> String {
    let mut text = text.to_owned();
    for edit in edits {
        let mut lines: Vec<&str> = text.split('\n').collect();
        let count = lines.len();
        match *edit {
            Edit::Insert(at, line) => lines.insert(at % (count + 1), line),
            Edit::Delete(at) => {
                lines.remove(at % count);
            }
            Edit::Replace(at, line) => lines[at % count] = line,
            Edit::Move(from, to) => {
                let line = lines.remove(from % count);
                lines.insert(to % count, line);
            }
            Edit::Type(at, c) => {
                let mut chars: Vec<char> = text.chars().collect();
                chars.insert(at % (chars.len() + 1), c);
                text = chars.into_iter().collect();
                continue;
            }
        }
        text = lines.join("\n");
    }
    text
}

/// A base and two drafts that were made from it, or three unrelated texts.
fn drafts() -> impl Strategy<Value = [String; 3]> {
    let raw = || "[가-깋a-c0-9 .\n\r\u{301}\u{200d}👩🇰🏽]{0,24}";
    let edited = (
        vec(select(&LINES[..]), 0..9),
        vec(edit(), 0..5),
        vec(edit(), 0..5),
    );
    prop_oneof![
        6 => edited.prop_map(|(lines, mine, theirs)| {
            let base = lines.join("\n");
            let (mine, theirs) = (apply(&base, &mine), apply(&base, &theirs));
            [base, mine, theirs]
        }),
        1 => [raw(), raw(), raw()],
    ]
}

fn run([base, mine, theirs]: &[String; 3]) -> Merge {
    merge(base, mine, theirs).unwrap()
}

/// The text when every choice goes to one side.
fn picked(result: &Merge, [_, mine, theirs]: &[String; 3], pick: Pick) -> Merged {
    match result {
        Merge::Merged(merged) => merged.clone(),
        Merge::Conflicted(conflict) => {
            let is_choice = |s: &&Segment| matches!(s, Segment::Choice { .. });
            let count = conflict.segments.iter().filter(is_choice).count();
            resolve(
                Some(conflict),
                mine,
                theirs,
                &Resolution::Picks(vec![pick; count]),
            )
            .unwrap()
        }
    }
}

/// Lines without their endings, which are not listed.
fn lines(text: &str) -> Vec<String> {
    let line = |line: &str| line.trim_end_matches('\r').to_owned();
    text.split('\n').map(line).collect()
}

/// The lines that a person can see. Blank lines and spaces at the end are layout, and may follow
/// the lines around them.
fn visible_lines(text: &str) -> Vec<String> {
    let lines = lines(text).into_iter();
    lines
        .map(|line| line.trim_end().to_owned())
        .filter(|line| line.chars().any(char::is_alphanumeric))
        .collect()
}

fn undo(lines: &mut Vec<String>, notices: &[Notice]) {
    for notice in notices.iter().rev() {
        let before = match notice.change {
            Change::Inserted => Vec::new(),
            Change::Deleted | Change::Edited => self::lines(&notice.before),
        };
        lines.splice(notice.line..notice.line + notice.lines, before);
    }
}

fn swapped(result: Merge) -> Merge {
    let swap = |notices: Vec<Notice>| {
        let turn = |notice: Notice| Notice {
            origin: match notice.origin {
                Origin::Mine => Origin::Theirs,
                Origin::Theirs => Origin::Mine,
                Origin::Both => Origin::Both,
            },
            ..notice
        };
        notices.into_iter().map(turn).collect()
    };
    match result {
        Merge::Merged(merged) => Merge::Merged(Merged {
            notices: swap(merged.notices),
            ..merged
        }),
        Merge::Conflicted(conflict) => {
            let turn = |segment| match segment {
                Segment::Agreed { lines, notices } => Segment::Agreed {
                    lines,
                    notices: swap(notices),
                },
                Segment::Choice {
                    base,
                    mine,
                    theirs,
                    combined,
                } => Segment::Choice {
                    base,
                    mine: theirs,
                    theirs: mine,
                    combined,
                },
            };
            Merge::Conflicted(Conflict {
                segments: conflict.segments.into_iter().map(turn).collect(),
            })
        }
    }
}

/// The same cases every time. `PROPTEST_CASES` asks for a longer run, which gets new ones.
fn config() -> ProptestConfig {
    let mut config = ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    };
    if std::env::var("PROPTEST_CASES").is_err() {
        config.cases = 500;
        config.rng_seed = RngSeed::Fixed(10);
    }
    config
}

proptest! {
    #![proptest_config(config())]

    /// Editing some lines changes no line ending, also not in a draft with both kinds.
    #[test]
    fn every_line_keeps_its_ending(lines in vec((any::<bool>(), 0..3u8), 1..10)) {
        let draft = |edited: &dyn Fn(u8) -> bool| -> String {
            let count = lines.len();
            lines.iter().enumerate().map(|(at, (crlf, by))| {
                let text = format!("{at}번 줄{}", if edited(*by) { " 고침" } else { "" });
                let end = match crlf {
                    _ if at + 1 == count => "",
                    true => "\r\n",
                    false => "\n",
                };
                text + end
            }).collect()
        };
        let (mine, theirs) = (draft(&|by| by == 1), draft(&|by| by == 2));
        let Merge::Merged(merged) = merge(&draft(&|_| false), &mine, &theirs).unwrap() else {
            panic!("a conflict");
        };
        prop_assert_eq!(merged.text, draft(&|by| by != 0));
    }

    /// One side adds lines with other endings below a last line that has none yet. The other side
    /// edits lines, and its last line says nothing about endings.
    #[test]
    fn an_edit_changes_no_ending_that_the_other_side_added(
        lines in vec((any::<bool>(), any::<bool>()), 1..8),
        added in vec(any::<bool>(), 1..4),
    ) {
        let draft = |is_edited: bool, added: &[bool]| -> String {
            let last = lines.len() - 1;
            let own = lines.iter().enumerate().map(|(at, (crlf, by_theirs))| {
                let edit = if is_edited && *by_theirs { " 고침" } else { "" };
                (format!("{at}번 줄{edit}"), if at < last { Some(*crlf) } else { added.first().copied() })
            });
            let new = (0..added.len()).map(|at| (format!("새 {at}"), added.get(at + 1).copied()));
            let end = |crlf| match crlf {
                None => "",
                Some(true) => "\r\n",
                Some(false) => "\n",
            };
            own.chain(new).map(|(text, crlf)| text + end(crlf)).collect()
        };
        let base = draft(false, &[]);
        let Merge::Merged(merged) = merge(&base, &draft(false, &added), &draft(true, &[])).unwrap() else {
            panic!("a conflict");
        };
        prop_assert_eq!(merged.text, draft(true, &added));
    }

    #[test]
    fn a_draft_that_only_one_side_changed_stays_as_it_is([base, mine, _] in drafts()) {
        let whole = Merge::Merged(Merged { text: mine.clone(), notices: vec![] });
        prop_assert_eq!(merge(&base, &mine, &base).unwrap(), whole.clone());
        prop_assert_eq!(merge(&base, &base, &mine).unwrap(), whole.clone());
        prop_assert_eq!(merge(&base, &mine, &mine).unwrap(), whole);
    }

    #[test]
    fn both_devices_get_the_same_result(drafts in drafts()) {
        let [base, mine, theirs] = drafts.clone();
        prop_assert_eq!(run(&[base, theirs, mine]), swapped(run(&drafts)));
    }

    /// Every automatic change is listed: without the listed changes, the base is left.
    #[test]
    fn undoing_the_listed_changes_gives_the_base(drafts in drafts()) {
        let [base, mine, theirs] = &drafts;
        if mine == base || theirs == base || mine == theirs {
            return Ok(());
        }
        let mut found = Vec::new();
        match run(&drafts) {
            Merge::Merged(merged) => {
                // An empty text can be one blank line or none.
                if merged.text.is_empty() {
                    return Ok(());
                }
                found = lines(&merged.text);
                undo(&mut found, &merged.notices);
            }
            Merge::Conflicted(conflict) => {
                for segment in conflict.segments {
                    match segment {
                        Segment::Agreed { mut lines, notices } => {
                            undo(&mut lines, &notices);
                            found.extend(lines);
                        }
                        Segment::Choice { base, .. } => found.extend(base),
                    }
                }
                found = lines(&found.join("\n"));
            }
        }
        prop_assert_eq!(found, lines(base));
    }

    /// A choice between the complete drafts gives one of them, to the last character. Line endings
    /// are merged on their own, so a draft with other endings can change those.
    #[test]
    fn a_complete_version_stays_as_it_was_written(drafts in drafts()) {
        let result = run(&drafts);
        let Merge::Conflicted(conflict) = &result else {
            return Ok(());
        };
        let has_endings = drafts.iter().any(|draft| draft.contains("\r\n"));
        if conflict.segments.len() == 1 && !has_endings {
            prop_assert_eq!(&picked(&result, &drafts, Pick::Mine).text, &drafts[1]);
            prop_assert_eq!(&picked(&result, &drafts, Pick::Theirs).text, &drafts[2]);
        }
    }

    #[test]
    fn a_line_that_nobody_touched_stays(drafts in drafts()) {
        let [base, mine, theirs] = drafts.clone().map(|text| visible_lines(&text));
        let result = run(&drafts);
        for pick in [Pick::Mine, Pick::Theirs] {
            let text = visible_lines(&picked(&result, &drafts, pick).text);
            let count = |all: &[String], line| all.iter().filter(|l| *l == line).count();
            for line in &base {
                let kept = count(&mine, line).min(count(&theirs, line)) >= count(&base, line);
                prop_assert!(!kept || text.contains(line), "{line:?} is lost in {text:?}");
            }
        }
    }

    /// What one side added is in the text, or in a choice.
    #[test]
    fn an_added_line_stays_visible(drafts in drafts()) {
        let [base, mine, theirs] = drafts.clone().map(|text| visible_lines(&text));
        let result = run(&drafts);
        for (pick, side) in [(Pick::Mine, mine), (Pick::Theirs, theirs)] {
            let text = picked(&result, &drafts, pick).text;
            for line in side.iter().filter(|line| !base.contains(line)) {
                prop_assert!(visible_lines(&text).contains(line), "{line:?} is lost in {text:?}");
            }
        }
    }

    #[test]
    fn no_character_is_torn_apart(drafts in drafts()) {
        let known: BTreeSet<&str> = drafts.iter().flat_map(|text| text.graphemes(true)).collect();
        let result = run(&drafts);
        for pick in [Pick::Mine, Pick::Theirs] {
            for character in picked(&result, &drafts, pick).text.graphemes(true) {
                let is_break = matches!(character, "\n" | "\r\n");
                prop_assert!(is_break || known.contains(character), "{character:?}");
            }
        }
    }

    #[test]
    fn a_merged_draft_is_never_over_the_limit(drafts in drafts(), size in 3_900..4_096usize) {
        let drafts = drafts.map(|text| {
            let padding = size.saturating_sub(text.chars().count() + 1);
            format!("{}\n{text}", "가".repeat(padding))
        });
        prop_assume!(drafts.iter().all(|text| fits(text, MAX_DRAFT)));
        if let Merge::Merged(merged) = run(&drafts) {
            prop_assert!(fits(&merged.text, MAX_DRAFT));
        }
    }
}

/// Drafts in which the first word names a line, so that every line can be followed.
mod followed {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Debug, Clone)]
    enum Op {
        Edit(usize),
        Space(usize),
        Delete(usize),
        Insert(usize),
        Move(usize, usize),
    }

    fn ops() -> impl Strategy<Value = Vec<Op>> {
        let at = 0..64usize;
        let op = prop_oneof![
            3 => at.clone().prop_map(Op::Edit),
            1 => at.clone().prop_map(Op::Space),
            2 => at.clone().prop_map(Op::Delete),
            2 => at.clone().prop_map(Op::Insert),
            3 => (at.clone(), at).prop_map(|(from, to)| Op::Move(from, to)),
        ];
        vec(op, 1..7)
    }

    /// A sentence, a field or an amount.
    fn line(number: usize) -> String {
        match number % 3 {
            0 => format!("줄{number} 회의 자료를 미리 준비하기"),
            1 => format!("기한{number}: 화요일"),
            _ => format!("예산{number} 100"),
        }
    }

    /// The new value shares no word with the old one, apart from the name.
    fn edited(line: &str, side: &str, count: usize) -> String {
        match line.split_once(' ') {
            Some((name, rest)) if name.starts_with('줄') => format!("{name} {rest} {side}{count}"),
            Some((name, _)) if name.starts_with("예산") => {
                format!("{name} {}", count * 1000 + side.len())
            }
            Some((name, _)) => format!("{name} {side}요일{count}"),
            None => format!("{line} {side}{count}"),
        }
    }

    fn apply(base: &[String], ops: &[Op], side: &str) -> Vec<String> {
        let mut lines = base.to_vec();
        for (count, op) in ops.iter().enumerate() {
            let size = lines.len();
            match *op {
                Op::Insert(at) => {
                    lines.insert(at % (size + 1), format!("새{side}{count} {side}의 줄"))
                }
                _ if size == 0 => {}
                Op::Edit(at) => lines[at % size] = edited(&lines[at % size], side, count),
                Op::Space(at) => lines[at % size].push(' '),
                Op::Delete(at) => {
                    lines.remove(at % size);
                }
                Op::Move(from, to) => {
                    let line = lines.remove(from % size);
                    lines.insert(to % size, line);
                }
            }
        }
        lines
    }

    /// The base, mine and theirs.
    fn drafts() -> impl Strategy<Value = [Vec<String>; 3]> {
        (1..9usize, ops(), ops()).prop_map(|(size, mine, theirs)| {
            let base: Vec<String> = (0..size).map(line).collect();
            let (mine, theirs) = (apply(&base, &mine, "나"), apply(&base, &theirs, "남"));
            [base, mine, theirs]
        })
    }

    type Lines<'a> = BTreeMap<&'a str, Vec<&'a str>>;

    fn name(line: &str) -> &str {
        line.trim_end()
            .trim_end_matches(':')
            .split(' ')
            .next()
            .unwrap()
            .trim_end_matches(':')
    }

    fn by_name(lines: &[String]) -> Lines<'_> {
        let mut out = Lines::new();
        for line in lines.iter().filter(|line| !line.is_empty()) {
            out.entry(name(line)).or_default().push(line);
        }
        out
    }

    fn place(lines: &[String], wanted: &str) -> Option<usize> {
        lines.iter().position(|line| name(line) == wanted)
    }

    fn texts(drafts: &[Vec<String>; 3]) -> [String; 3] {
        drafts.each_ref().map(|lines| lines.join("\n"))
    }

    /// The result when every choice goes to mine, and when every choice goes to theirs.
    fn answers(result: &Merge, drafts: &[String; 3]) -> [Vec<String>; 2] {
        [Pick::Mine, Pick::Theirs].map(|pick| lines(&picked(result, drafts, pick).text))
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn a_line_that_both_changed_differently_asks(drafts in drafts()) {
            let result = run(&texts(&drafts));
            let [base, mine, theirs] = drafts.each_ref().map(|lines| by_name(lines));
            for (name, old) in &base {
                let (mine, theirs) = (mine.get(name), theirs.get(name));
                let both = mine != Some(old) && theirs != Some(old) && mine != theirs;
                prop_assert!(!both || matches!(result, Merge::Conflicted(_)), "{name}: {result:?}");
            }
        }

        #[test]
        fn a_merge_without_a_question_has_each_line_as_its_only_editor_left_it(drafts in drafts()) {
            let Merge::Merged(merged) = run(&texts(&drafts)) else {
                return Ok(());
            };
            let found = lines(&merged.text);
            let found = by_name(&found);
            let [base, mine, theirs] = drafts.each_ref().map(|lines| by_name(lines));
            for (name, lines) in &found {
                prop_assert!(lines.len() == 1, "{name} is twice in {:?}", merged.text);
            }
            for (name, old) in &base {
                let (mine, theirs) = (mine.get(name), theirs.get(name));
                let wanted = if mine == Some(old) { theirs } else { mine };
                prop_assert_eq!(found.get(name), wanted);
            }
            for (name, new) in mine.iter().chain(&theirs).filter(|(name, _)| !base.contains_key(*name)) {
                prop_assert_eq!(found.get(name), Some(new));
            }
        }

        #[test]
        fn no_answer_leaves_a_line_twice(drafts in drafts()) {
            let texts = texts(&drafts);
            for text in answers(&run(&texts), &texts) {
                for (name, lines) in by_name(&text) {
                    prop_assert!(lines.len() == 1, "{name} is twice in {text:?}");
                }
            }
        }

        /// Each choice can get another answer.
        #[test]
        fn mixed_answers_keep_every_line_that_both_have_once(
            drafts in drafts(),
            picks in vec(prop_oneof![Just(Pick::Mine), Just(Pick::Theirs)], 9),
        ) {
            let [base, mine, theirs] = texts(&drafts);
            let Merge::Conflicted(conflict) = run(&[base, mine.clone(), theirs.clone()]) else {
                return Ok(());
            };
            let choices = conflict.segments.iter().filter(|s| matches!(s, Segment::Choice { .. }));
            let picks = Resolution::Picks(picks[..choices.count()].to_vec());
            let text = lines(&resolve(Some(&conflict), &mine, &theirs, &picks).unwrap().text);
            let (found, mine, theirs) = (by_name(&text), by_name(&drafts[1]), by_name(&drafts[2]));
            for (name, lines) in &found {
                prop_assert!(lines.len() == 1, "{name} is twice in {text:?}");
            }
            for name in mine.keys().filter(|name| theirs.contains_key(*name)) {
                prop_assert!(found.contains_key(name), "{name} is lost in {text:?}");
            }
        }

        /// This holds for what only that side changed, and for every line of a choice.
        #[test]
        fn an_answer_has_every_line_as_that_side_wrote_it(drafts in drafts()) {
            let texts = texts(&drafts);
            let result = run(&texts);
            let asked: Vec<String> = match &result {
                Merge::Merged(_) => Vec::new(),
                Merge::Conflicted(conflict) => {
                    let choices = conflict.segments.iter().filter_map(|segment| match segment {
                        Segment::Agreed { .. } => None,
                        Segment::Choice { base, mine, theirs, .. } => Some([base, mine, theirs]),
                    });
                    choices.flatten().flatten().cloned().collect()
                }
            };
            let asked = by_name(&asked);
            let [base, mine, theirs] = drafts.each_ref().map(|lines| by_name(lines));
            let answers = answers(&result, &texts);
            for (text, own, other) in [(&answers[0], &mine, &theirs), (&answers[1], &theirs, &mine)] {
                let found = by_name(text);
                for name in base.keys().chain(own.keys()).chain(asked.keys()) {
                    let is_own = other.get(name) == base.get(name) && own.get(name) != base.get(name);
                    if is_own || asked.contains_key(name) {
                        prop_assert!(found.get(name) == own.get(name), "{name} in {text:?}");
                    }
                }
            }
        }

        /// An answer may only undo the order that the other side made.
        #[test]
        fn an_order_that_one_side_made_holds_or_asks(drafts in drafts()) {
            let texts = texts(&drafts);
            let result = run(&texts);
            let is_merged = matches!(result, Merge::Merged(_));
            let [base, mine, theirs] = &drafts;
            let answers = answers(&result, &texts);
            for (text, own, other) in [(&answers[0], mine, theirs), (&answers[1], theirs, mine)] {
                for (index, a) in base.iter().enumerate() {
                    for b in &base[index + 1..] {
                        let order = |lines: &[String]| Some(place(lines, name(a))? < place(lines, name(b))?);
                        let Some(found) = order(text) else { continue };
                        prop_assert!(order(own) != Some(false) || !found, "{a:?} {b:?} in {text:?}");
                        let undone = is_merged && order(other) == Some(false) && found;
                        prop_assert!(!undone, "{a:?} {b:?} in {text:?}");
                    }
                }
            }
        }
    }
}

/// Drafts in which every line keeps the number at its end. An edit leaves the first word too, which
/// makes the line look like the old one, or nothing else, so that no rule about words can follow it.
mod reworded {
    use super::*;

    const WORDS: [&str; 7] = ["회의", "우유", "예산", "청소", "서류", "전화", "여행"];

    #[derive(Debug, Clone)]
    enum Op {
        Edit(usize, bool),
        Delete(usize),
        Move(usize, usize),
        MoveAndEdit(usize, usize, bool),
    }

    fn ops() -> impl Strategy<Value = Vec<Op>> {
        let at = 0..64usize;
        let op = prop_oneof![
            (at.clone(), any::<bool>()).prop_map(|(at, is_alike)| Op::Edit(at, is_alike)),
            at.clone().prop_map(Op::Delete),
            (at.clone(), at.clone()).prop_map(|(from, to)| Op::Move(from, to)),
            (at.clone(), at, any::<bool>())
                .prop_map(|(from, to, is_alike)| Op::MoveAndEdit(from, to, is_alike)),
        ];
        vec(op, 1..5)
    }

    fn apply(base: &[String], ops: &[Op], side: &str) -> Vec<String> {
        let mut lines = base.to_vec();
        for (count, op) in ops.iter().enumerate() {
            let size = lines.len();
            let edited = |line: &str, is_alike: bool| {
                let start = if is_alike {
                    line.split(' ').next().unwrap()
                } else {
                    "고쳐"
                };
                format!("{start} {side}{count} {}", number(line))
            };
            match *op {
                _ if size == 0 => {}
                Op::Edit(at, is_alike) => lines[at % size] = edited(&lines[at % size], is_alike),
                Op::Delete(at) => {
                    lines.remove(at % size);
                }
                Op::Move(from, to) => {
                    let line = lines.remove(from % size);
                    lines.insert(to % size, line);
                }
                Op::MoveAndEdit(from, to, is_alike) => {
                    let line = edited(&lines.remove(from % size), is_alike);
                    lines.insert(to % size, line);
                }
            }
        }
        lines
    }

    fn number(line: &str) -> &str {
        line.rsplit(' ').next().unwrap()
    }

    fn versions<'a>(lines: &'a [String], wanted: &str) -> Vec<&'a String> {
        let lines = lines.iter();
        lines.filter(|line| number(line) == wanted).collect()
    }

    proptest! {
        #![proptest_config(config())]

        /// The question shows a line that one side took away and did not replace there. The answer
        /// for the other side then has the line once and as that side wrote it.
        #[test]
        fn an_answer_has_a_line_of_the_question_as_that_side_wrote_it(
            size in 1..=WORDS.len(), mine in ops(), theirs in ops(),
        ) {
            let base: Vec<String> = WORDS[..size].iter().enumerate().map(|(at, word)| format!("{word} 원래 {at}")).collect();
            let sides = [apply(&base, &mine, "나"), apply(&base, &theirs, "남")];
            let texts = [base.join("\n"), sides[0].join("\n"), sides[1].join("\n")];
            let result = run(&texts);
            let Merge::Conflicted(conflict) = &result else {
                return Ok(());
            };
            for (is_mine, pick, own) in [(true, Pick::Mine, &sides[0]), (false, Pick::Theirs, &sides[1])] {
                let text = lines(&picked(&result, &texts, pick).text);
                for segment in &conflict.segments {
                    let Segment::Choice { base, mine, theirs, .. } = segment else { continue };
                    // A side that replaced its lines in this place is asked about them here only.
                    let other = if is_mine { theirs } else { mine };
                    let gone = base.iter().filter(|line| !other.contains(line)).count();
                    let new = other.iter().filter(|line| !base.contains(line)).count();
                    if new >= gone {
                        continue;
                    }
                    for line in base {
                        let (found, wanted) = (versions(&text, number(line)), versions(own, number(line)));
                        prop_assert_eq!(found, wanted, "{} in {:?}", line, text);
                    }
                }
            }
        }
    }
}

/// Drafts with lines that are there more than once, and lines without a letter.
mod repeated {
    use super::*;

    const LINES: [&str; 8] = [
        "- [ ] 확인",
        "금액: 100원",
        "---",
        "👍",
        "→",
        "우유",
        "빵",
        "",
    ];

    /// Most edits copy, move or delete a line.
    fn ops() -> impl Strategy<Value = Vec<Edit>> {
        let at = 0..64usize;
        let op = prop_oneof![
            2 => (at.clone(), select(&LINES[..])).prop_map(|(at, line)| Edit::Insert(at, line)),
            2 => at.clone().prop_map(Edit::Delete),
            1 => (at.clone(), select(&LINES[..])).prop_map(|(at, line)| Edit::Replace(at, line)),
            3 => (at.clone(), at).prop_map(|(from, to)| Edit::Move(from, to)),
        ];
        vec(op, 0..4)
    }

    fn count(text: &str, line: &str) -> usize {
        lines(text).iter().filter(|own| *own == line).count()
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn a_line_is_there_as_often_as_a_side_wrote_it(
            base in vec(select(&LINES[..]), 0..7), mine in ops(), theirs in ops(),
            picks in vec(any::<bool>(), 10),
        ) {
            let base = base.join("\n");
            let (mine, theirs) = (apply(&base, &mine), apply(&base, &theirs));
            let result = merge(&base, &mine, &theirs).unwrap();
            let choices: Vec<&Segment> = match &result {
                Merge::Merged(_) => Vec::new(),
                Merge::Conflicted(conflict) => {
                    let all = conflict.segments.iter();
                    all.filter(|segment| matches!(segment, Segment::Choice { .. })).collect()
                }
            };
            let is_asked = |line: &str| choices.iter().any(|choice| match choice {
                Segment::Choice { base, mine, theirs, .. } => {
                    [base, mine, theirs].into_iter().flatten().any(|own| own == line)
                }
                Segment::Agreed { .. } => false,
            });
            let mixed: Vec<Pick> = picks[..choices.len()]
                .iter()
                .map(|is_mine| if *is_mine { Pick::Mine } else { Pick::Theirs })
                .collect();
            let answers = [vec![Pick::Mine; choices.len()], vec![Pick::Theirs; choices.len()], mixed];
            for (at, picks) in answers.into_iter().enumerate() {
                let text = match &result {
                    Merge::Merged(merged) => merged.text.clone(),
                    Merge::Conflicted(conflict) => {
                        let picks = Resolution::Picks(picks);
                        resolve(Some(conflict), &mine, &theirs, &picks).unwrap().text
                    }
                };
                for line in LINES.iter().filter(|line| !line.is_empty()) {
                    let [base, mine, theirs, found] =
                        [&base, &mine, &theirs, &text].map(|text| count(text, line));
                    prop_assert!(
                        (mine.min(theirs)..=mine.max(theirs)).contains(&found),
                        "{line} {found} times in {text:?}"
                    );
                    // Only one side changed the number. An answer for the other side can undo that.
                    let is_undone = |expected_in: usize| is_asked(line) && (at == 2 || at == expected_in);
                    if (theirs == base && !is_undone(1)) || (mine == base && !is_undone(0)) {
                        let changed = if theirs == base { mine } else { theirs };
                        prop_assert!(found == changed, "{line} {found} times in {text:?}");
                    }
                }
            }
        }
    }
}
