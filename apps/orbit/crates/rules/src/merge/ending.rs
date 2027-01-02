//! Line endings are invisible, so they are merged apart from the text and are not listed. A line
//! that ends with a carriage return and a line feed keeps the carriage return.

/// The drafts as lines. When one side changed every line ending, the whole merge uses its ending.
pub fn split_all(drafts: [&str; 3]) -> [Vec<String>; 3] {
    let [base, mine, theirs] = drafts.map(only_ending);
    let changed = |side: Option<bool>| side.filter(|side| base.is_some_and(|base| base != *side));
    let mut sides = drafts.map(split);
    // A side of one line says nothing about endings.
    if let Some(ending) = sides[0].last().map(|line| is_crlf(line)) {
        for side in &mut sides[1..] {
            if let [line] = side.as_mut_slice() {
                *line = with_ending(text(line), ending);
            }
        }
    }
    if let Some(crlf) = changed(mine).or(changed(theirs)) {
        for line in sides.iter_mut().flatten() {
            *line = with_ending(text(line), crlf);
        }
    }
    sides
}

/// Whether every line ends with a carriage return, or none does. `None` for a mix.
fn only_ending(draft: &str) -> Option<bool> {
    let breaks = draft.matches('\n').count();
    let crlf = draft.matches("\r\n").count();
    (breaks > 0 && (crlf == 0 || crlf == breaks)).then_some(crlf > 0)
}

/// The last line has no ending. It gets the one before it, in case another line follows it in
/// the merged text.
pub fn split(draft: &str) -> Vec<String> {
    let mut lines: Vec<String> = draft.split('\n').map(str::to_owned).collect();
    if let [.., before, last] = lines.as_mut_slice()
        && is_crlf(before)
        && !is_crlf(last)
    {
        last.push('\r');
    }
    lines
}

/// The lines of a text that a person typed in place of `line`.
pub fn split_like(typed: &str, line: Option<&String>) -> Vec<String> {
    let crlf = line.is_some_and(|line| is_crlf(line));
    split(typed)
        .iter()
        .map(|typed| with_ending(text(typed), crlf))
        .collect()
}

pub fn join(lines: &[String]) -> String {
    let joined = lines.join("\n");
    text(&joined).to_owned()
}

/// The line without its ending.
pub fn text(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

fn is_crlf(line: &str) -> bool {
    line.ends_with('\r')
}

fn with_ending(text: &str, crlf: bool) -> String {
    format!("{text}{}", if crlf { "\r" } else { "" })
}

/// `text` with the ending of the side that changed it.
pub fn merge(text: &str, [base, mine, theirs]: [&str; 3]) -> String {
    let changed = if is_crlf(mine) == is_crlf(base) {
        theirs
    } else {
        mine
    };
    with_ending(text, is_crlf(changed))
}
