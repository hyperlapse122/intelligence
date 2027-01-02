/// Limits count Unicode scalars, so that a text has the same length in every language.
pub const MAX_DRAFT: usize = 4096;
pub const MAX_TITLE: usize = 120;
pub const MAX_QUERY: usize = 4096;

pub fn fits(text: &str, limit: usize) -> bool {
    text.chars().nth(limit).is_none()
}

/// Text on one line: not blank, no control characters.
pub fn is_line(text: &str, limit: usize) -> bool {
    fits(text, limit) && !text.trim().is_empty() && !text.chars().any(char::is_control)
}

/// Like [`is_line`], with tabs and line breaks.
pub fn is_block(text: &str, limit: usize) -> bool {
    fits(text, limit)
        && !text.trim().is_empty()
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n'))
}
