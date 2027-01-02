//! Line edits with the same earliest-longest match ordering as difflib.
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeSet, HashMap},
    ops::Range,
};

fn lines(text: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if matches!(
            c,
            '\n' | '\r' | '\x0b' | '\x0c' | '\x1c'..='\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}'
        ) && !(c == '\r' && text[i + 1..].starts_with('\n'))
        {
            let end = i + c.len_utf8();
            result.push(&text[start..end]);
            start = end;
        }
    }
    if start < text.len() {
        result.push(&text[start..])
    }
    result
}

struct Edit {
    old: Range<usize>,
    new: Range<usize>,
}
fn changes(a: &[&str], b: &[&str], autojunk: bool) -> Vec<Edit> {
    let mut index = HashMap::<_, Vec<usize>>::new();
    for (i, line) in b.iter().enumerate() {
        index.entry(*line).or_default().push(i);
    }
    if autojunk && b.len() >= 200 {
        index.retain(|_, v| v.len() <= 1 + b.len() / 100);
    }
    let mut todo = vec![(0, a.len(), 0, b.len())];
    let mut matches = Vec::new();
    while let Some((lo, hi, left, right)) = todo.pop() {
        let (mut x, mut y, mut len) = (lo, left, 0);
        let mut prev = HashMap::new();
        for (i, line) in a.iter().enumerate().take(hi).skip(lo) {
            let mut next = HashMap::new();
            if let Some(positions) = index.get(line) {
                for &j in &positions[positions.partition_point(|&j| j < left)..] {
                    if j >= right {
                        break;
                    }
                    let k = 1 + prev.get(&j).copied().unwrap_or(0);
                    next.insert(j + 1, k);
                    if k > len {
                        (x, y, len) = (i + 1 - k, j + 1 - k, k);
                    }
                }
            }
            prev = next;
        }
        // Frequent lines may extend a match even when excluded from the index.
        while x > lo && y > left && a[x - 1] == b[y - 1] {
            x -= 1;
            y -= 1;
            len += 1;
        }
        while x + len < hi && y + len < right && a[x + len] == b[y + len] {
            len += 1;
        }
        if len == 0 {
            continue;
        }
        matches.push((x, y, len));
        if lo < x && left < y {
            todo.push((lo, x, left, y))
        }
        if x + len < hi && y + len < right {
            todo.push((x + len, hi, y + len, right))
        }
    }
    matches.sort_unstable();
    matches.push((a.len(), b.len(), 0));
    let (mut i, mut j) = (0, 0);
    let mut edits = Vec::new();
    for (x, y, len) in matches {
        if x != i || y != j {
            edits.push(Edit {
                old: i..x,
                new: j..y,
            });
        }
        i = x + len;
        j = y + len;
    }
    edits
}

pub fn merge<'a>(base: &'a str, versions: impl Iterator<Item = &'a str>) -> Result<String> {
    let mut original = lines(base);
    let mut edits = BTreeSet::new();
    for text in versions {
        let replacement = lines(text);
        ensure!(
            original.len().max(replacement.len()) <= 1024,
            "Too many lines for automatic consolidation"
        );
        for e in changes(&original, &replacement, false) {
            edits.insert((e.old.start, e.old.end, replacement[e.new].to_vec()));
        }
    }
    let mut previous = None;
    for (start, end, replacement) in edits.into_iter().rev() {
        if let Some((c, d)) = previous {
            ensure!(
                c > end || (c == end && start != end && c != d),
                "Conflicting skill edits require manual review"
            );
        }
        original.splice(start..end, replacement);
        previous = Some((start, end));
    }
    Ok(original.concat())
}

fn range(start: usize, end: usize) -> String {
    match end - start {
        0 => format!("{start},0"),
        1 => (start + 1).to_string(),
        len => format!("{},{len}", start + 1),
    }
}
fn append(out: &mut String, prefix: char, lines: &[&str]) {
    for line in lines {
        out.push(prefix);
        out.push_str(line);
        if !line.ends_with('\n') {
            out.push_str("\n\\ No newline at end of file\n");
        }
    }
}
pub fn diff(name: &str, base: &str, content: &str) -> String {
    let a = lines(base);
    let b = lines(content);
    let changes = changes(&a, &b, true);
    let mut out = String::new();
    if !changes.is_empty() {
        out = format!("--- active/{name}/SKILL.md\n+++ proposal/{name}/SKILL.md\n");
    }
    for group in changes.chunk_by(|l, r| r.old.start - l.old.end <= 6) {
        let first = &group[0];
        let last = &group[group.len() - 1];
        let mut pos = first.old.start.saturating_sub(3);
        let end = (last.old.end + 3).min(a.len());
        let old = range(pos, end);
        let new = range(
            first.new.start.saturating_sub(3),
            (last.new.end + 3).min(b.len()),
        );
        out.push_str(&format!("@@ -{old} +{new} @@\n"));
        for e in group {
            append(&mut out, ' ', &a[pos..e.old.start]);
            append(&mut out, '-', &a[e.old.clone()]);
            append(&mut out, '+', &b[e.new.clone()]);
            pos = e.old.end;
        }
        append(&mut out, ' ', &a[pos..end]);
    }
    out
}
