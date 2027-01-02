//! What a search of memory returns on every host.
use serde_json::Value;

/// A run keeps this many characters of the output of a tool. The rest is for the host's own fields.
const LIMIT: usize = crate::OUTPUT_LIMIT - 64;
const EXCERPT: usize = 2048;

/// The start of a stored text. `memory_get` returns all of it.
pub fn excerpt(text: &str) -> String {
    let start = &text[..text.floor_char_boundary(EXCERPT)];
    let more = if start.len() < text.len() {
        "… (use memory_get for the rest)"
    } else {
        ""
    };
    format!("{start}{more}")
}

/// Joins the nearest entries with entries that were found by their words, because they have no
/// vector of the current model. No score compares the two, so they take turns. An entry that does
/// not fit makes room for the next.
pub fn join(nearest: Vec<Value>, matching: Vec<Value>) -> Vec<Value> {
    let (mut nearest, mut matching) = (nearest.into_iter(), matching.into_iter());
    let turns = std::iter::from_fn(|| match (nearest.next(), matching.next()) {
        (None, None) => None,
        turn => Some([turn.0, turn.1]),
    });
    let mut size = 0;
    turns
        .flatten()
        .flatten()
        .filter(|entry| {
            let length = entry.to_string().chars().count() + 1;
            let fits = size + length <= LIMIT;
            size += if fits { length } else { 0 };
            fits
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entries(name: &str, size: usize) -> Vec<Value> {
        let text = excerpt(&"한".repeat(size));
        (0..5)
            .map(|i| json!({"key":format!("{name}{i}"),"value":text}))
            .collect()
    }
    fn keys(found: &[Value]) -> Vec<&str> {
        found.iter().filter_map(|e| e["key"].as_str()).collect()
    }

    #[test]
    fn vectors_and_words_take_turns() {
        let found = join(entries("near", 1), entries("word", 1)[..2].to_vec());
        let order = [
            "near0", "word0", "near1", "word1", "near2", "near3", "near4",
        ];
        assert_eq!(keys(&found), order);
        assert_eq!(join(entries("near", 1), vec![]).len(), 5);
        assert_eq!(join(vec![], entries("word", 1)).len(), 5);
    }

    #[test]
    fn a_result_fits_into_a_run_and_keeps_what_still_fits() {
        // Quotes take two characters in the output.
        let large = json!({"key":"large","value":excerpt(&"\"".repeat(4096))});
        let found = join(vec![large; 5], entries("word", 1)[..1].to_vec());
        assert_eq!(keys(&found), ["large", "word0"]);
        let found = join(entries("near", 4096), entries("word", 4096));
        assert!(json!(found).to_string().chars().count() <= LIMIT);
        assert!(found.len() > 5);
    }

    #[test]
    fn a_long_text_says_that_it_was_cut() {
        assert_eq!(excerpt("short"), "short");
        assert_eq!(excerpt(&"x".repeat(EXCERPT)), "x".repeat(EXCERPT));
        let cut = excerpt(&"한".repeat(EXCERPT));
        assert!(cut.starts_with("한") && cut.ends_with("memory_get for the rest)"));
        assert!(cut.len() < EXCERPT + 64);
    }
}
