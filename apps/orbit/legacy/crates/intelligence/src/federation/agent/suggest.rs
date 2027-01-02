use std::collections::BTreeSet;

use serde::Serialize;

use super::{Citation, Document, graph};

/// A suggested next step or a document related to positively rated material.
/// Suggestions are informational; generating them does not perform any action.
#[derive(Clone, Debug, Serialize)]
pub struct Suggestion {
    pub citation: Citation,
    pub kind: SuggestionKind,
    pub title: String,
    pub reason: String,
    /// Exact excerpt from `evidence_field` at the byte offsets below.
    pub evidence: String,
    pub evidence_source: Citation,
    pub evidence_field: String,
    pub evidence_start: usize,
    pub evidence_end: usize,
    /// The positively rated document that supports a related-document suggestion.
    pub supporting_citation: Option<Citation>,
}

#[derive(Clone, Debug, Serialize)]
pub enum SuggestionKind {
    Action,
    RelatedDocument,
}

fn action_line(line: &str) -> bool {
    if line.len() > 4096
        || line.starts_with('>')
        || line.starts_with("- [x]")
        || line.starts_with("- [X]")
    {
        return false;
    }
    let lower = line.to_lowercase();
    [
        "todo", "to-do", "to do", "deadline", "due date", "할 일", "할일", "마감", "기한",
    ]
    .iter()
    .any(|marker| {
        lower.match_indices(marker).any(|(i, _)| {
            !marker.is_ascii()
                || (!lower[..i].ends_with(|c: char| c.is_ascii_alphanumeric())
                    && !lower[i + marker.len()..].starts_with(|c: char| c.is_ascii_alphanumeric()))
        })
    })
}

pub(super) fn suggest(docs: &[Document<'_>], limit: usize) -> Vec<Suggestion> {
    if limit == 0 {
        return Vec::new();
    }
    let mut result = Vec::new();
    for doc in docs.iter().filter(|doc| doc.weight >= 0) {
        let mut offset = 0;
        for line in doc.text.split_inclusive('\n') {
            let trimmed = line.trim();
            if !trimmed.is_empty() && action_line(trimmed) {
                let start = offset + line.len() - line.trim_start().len();
                let end = start + trimmed.len();
                result.push(Suggestion {
                    citation: doc.citation.clone(),
                    kind: SuggestionKind::Action,
                    title: doc.title.to_owned(),
                    reason: "Explicit action or deadline in document".to_owned(),
                    evidence: trimmed.to_owned(),
                    evidence_source: doc.citation.clone(),
                    evidence_field: "text".to_owned(),
                    evidence_start: start,
                    evidence_end: end,
                    supporting_citation: None,
                });
                if result.len() == limit {
                    return result;
                }
            }
            offset += line.len();
        }
    }

    if !docs.iter().any(|doc| doc.weight > 0) {
        return result;
    }
    let mut suggested: BTreeSet<_> = result.iter().map(|s| s.citation.clone()).collect();
    let entities: Vec<_> = docs
        .iter()
        .map(|doc| graph::located(doc.title, doc.text))
        .collect();
    for (seed_index, seed) in docs.iter().enumerate().filter(|(_, doc)| doc.weight > 0) {
        for (index, doc) in docs.iter().enumerate().filter(|(_, doc)| doc.weight >= 0) {
            if index == seed_index
                || doc.citation == seed.citation
                || suggested.contains(&doc.citation)
            {
                continue;
            }
            if let Some((entity, span)) = entities[index]
                .iter()
                .find(|(entity, _)| entities[seed_index].contains_key(entity))
            {
                let (field, start, end) = (
                    if span.field == graph::Field::Text {
                        "text"
                    } else {
                        "title"
                    },
                    span.start,
                    span.end,
                );
                let source = if field == "text" { doc.text } else { doc.title };
                result.push(Suggestion {
                    citation: doc.citation.clone(),
                    kind: SuggestionKind::RelatedDocument,
                    title: doc.title.to_owned(),
                    reason: format!(
                        "Shares {} with positively rated document: {}",
                        entity.name, seed.title
                    ),
                    evidence: source[start..end].to_owned(),
                    evidence_source: doc.citation.clone(),
                    evidence_field: field.to_owned(),
                    evidence_start: start,
                    evidence_end: end,
                    supporting_citation: Some(seed.citation.clone()),
                });
                suggested.insert(doc.citation.clone());
                if result.len() == limit {
                    return result;
                }
            }
        }
    }
    result
}
