//! What holds for every merge. The single cases are in `apps/orbit/tests/vectors`.

use orbit_rules::{
    merge::{Change, Conflict, Merge, Merged, Notice, Origin, Segment, merge, resolve},
    text::{MAX_DRAFT, fits},
};
use orbit_types::{Pick, Resolution};
use proptest::{collection::vec, prelude::*, sample::select};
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
                conflict,
                mine,
                theirs,
                &Resolution::Picks(vec![pick; count]),
            )
            .unwrap()
        }
    }
}

fn lines(text: &str) -> Vec<String> {
    let text = text.replace("\r\n", "\n");
    text.split(['\n', '\r']).map(str::to_owned).collect()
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
                ..conflict
            })
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 500,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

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
            }
        }
        prop_assert_eq!(found, lines(base));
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
