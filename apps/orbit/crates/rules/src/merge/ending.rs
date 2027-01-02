//! Line endings are invisible, so they are merged apart from the text and are not listed.

/// A line and what ends it. In a segment, a line that ends with a carriage return and a line feed
/// keeps the carriage return.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Line {
    pub text: String,
    is_crlf: bool,
    /// Nothing ends the last line of a draft. It gets the ending before it, in case another line
    /// follows it in the merged text, but the ending of any other line says more.
    is_last: bool,
}

/// The drafts as lines. When one side changed every line ending, the whole merge uses its ending.
pub fn split_all(drafts: [&str; 3]) -> [Vec<Line>; 3] {
    let [base, mine, theirs] = drafts.map(only_ending);
    let changed = |side: Option<bool>| side.filter(|side| base.is_some_and(|base| base != *side));
    let mut sides = drafts.map(split);
    if let Some(is_crlf) = changed(mine).or(changed(theirs)) {
        for line in sides.iter_mut().flatten() {
            line.is_crlf = is_crlf;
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

pub fn split(draft: &str) -> Vec<Line> {
    let count = draft.split('\n').count();
    let mut before = false;
    let lines = draft.split('\n').enumerate().map(|(at, line)| {
        let is_last = at + 1 == count;
        // No line feed follows the last line, so a carriage return at its end is text.
        let text = if is_last { line } else { text(line) };
        before = text != line || (is_last && before);
        Line {
            text: text.to_owned(),
            is_crlf: before,
            is_last,
        }
    });
    lines.collect()
}

/// The lines of a text that a person typed in place of `line`.
pub fn split_like(typed: &str, line: Option<&String>) -> Vec<String> {
    let is_crlf = line.is_some_and(|line| line.ends_with('\r'));
    let typed = split(typed).into_iter();
    typed
        .map(|typed| with_ending(&typed.text, is_crlf))
        .collect()
}

pub fn join(lines: &[String]) -> String {
    let joined = lines.join("\n");
    text(&joined).to_owned()
}

/// The line of a segment without its ending.
pub fn text(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

/// A text that ends with a carriage return always gets another one, so that [`join`] can tell the
/// text from the ending.
fn with_ending(text: &str, is_crlf: bool) -> String {
    let has_return = is_crlf || text.ends_with('\r');
    format!("{text}{}", if has_return { "\r" } else { "" })
}

impl Line {
    /// The line as its side wrote it. `same` are the lines in this place on all sides.
    pub fn as_written(&self, same: [Option<&Self>; 3]) -> String {
        if self.is_last {
            self.merged(&self.text, same)
        } else {
            with_ending(&self.text, self.is_crlf)
        }
    }

    /// `text` in place of this line, with the ending of the side that changed the ending.
    pub fn merged(&self, text: &str, [base, mine, theirs]: [Option<&Self>; 3]) -> String {
        let known =
            |line: Option<&Self>| line.filter(|line| !line.is_last).map(|line| line.is_crlf);
        let base = known(base);
        let mut sides = [known(mine), known(theirs)].into_iter().flatten();
        let is_crlf = match base {
            Some(base) => sides.find(|side| *side != base).unwrap_or(base),
            None => sides.max().unwrap_or(self.is_crlf),
        };
        with_ending(text, is_crlf)
    }
}
