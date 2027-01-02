use std::collections::BTreeSet;

use serde::Serialize;

use super::{Citation, Document, graph};

/// An extractive answer. Every statement in `text` is copied from an evidence span.
#[derive(Debug, Serialize)]
pub struct Answer {
    pub text: String,
    pub evidence: Vec<Evidence>,
    pub abstained: bool,
}

/// A UTF-8 byte range in the indicated source field, with its exact contents.
#[derive(Debug, Serialize)]
pub struct Evidence {
    pub citation: Citation,
    pub field: &'static str,
    pub start: usize,
    pub end: usize,
    pub quote: String,
    /// Shared entity used to connect this source to another source, when applicable.
    pub bridge: Option<String>,
}

struct Span<'a> {
    field: &'static str,
    start: usize,
    end: usize,
    text: &'a str,
}

fn spans<'a>(doc: &Document<'a>) -> Vec<Span<'a>> {
    let mut result = Vec::new();
    for (field, value) in [("title", doc.title), ("text", doc.text)] {
        let mut start = 0;
        for (at, ch) in value.char_indices() {
            if matches!(ch, '.' | '!' | '?' | '\n' | '。' | '！' | '？') {
                let end = if ch == '\n' { at } else { at + ch.len_utf8() };
                add_span(&mut result, field, value, start, end);
                start = at + ch.len_utf8();
            }
        }
        add_span(&mut result, field, value, start, value.len());
    }
    result
}

fn add_span<'a>(
    out: &mut Vec<Span<'a>>,
    field: &'static str,
    value: &'a str,
    start: usize,
    end: usize,
) {
    let slice = &value[start..end];
    let left = slice.len() - slice.trim_start().len();
    let right = slice.trim_end().len();
    if left < right {
        out.push(Span {
            field,
            start: start + left,
            end: start + right,
            text: &slice[left..right],
        });
    }
}

fn terms(query: &str) -> BTreeSet<String> {
    let mut result = BTreeSet::new();
    for word in query.split(|c: char| !c.is_alphanumeric()) {
        let word = word.to_lowercase();
        if word.is_empty() {
            continue;
        }
        let mut stem = word.as_str();
        for suffix in [
            "에서는",
            "으로",
            "에서",
            "에게",
            "까지",
            "부터",
            "이란",
            "이랑",
            "은",
            "는",
            "이",
            "가",
            "을",
            "를",
            "의",
            "에",
            "와",
            "과",
            "도",
        ] {
            if let Some(prefix) = stem.strip_suffix(suffix)
                && prefix.chars().count() >= 2
            {
                stem = prefix;
                break;
            }
        }
        if stem.chars().count() < 2
            || matches!(
                stem,
                "what"
                    | "is"
                    | "of"
                    | "in"
                    | "to"
                    | "on"
                    | "an"
                    | "by"
                    | "from"
                    | "project"
                    | "projects"
                    | "who"
                    | "where"
                    | "when"
                    | "which"
                    | "how"
                    | "the"
                    | "and"
                    | "for"
                    | "with"
                    | "was"
                    | "were"
                    | "are"
                    | "does"
                    | "did"
                    | "about"
                    | "tell"
                    | "프로젝트"
                    | "무엇"
                    | "누구"
                    | "어디"
                    | "언제"
                    | "어떤"
                    | "무슨"
                    | "알려줘"
                    | "알려주세요"
                    | "인가요"
                    | "있는"
                    | "관련"
                    | "대해"
            )
        {
            continue;
        }
        result.insert(stem.to_owned());
    }
    result
}

fn score(text: &str, terms: &BTreeSet<String>) -> usize {
    let lower = text.to_lowercase();
    terms
        .iter()
        .filter(|term| {
            if term.is_ascii() {
                lower
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .any(|token| token == term.as_str())
            } else {
                lower.contains(term.as_str())
            }
        })
        .count()
}

fn evidence(doc: &Document<'_>, span: &Span<'_>, bridge: Option<String>) -> Evidence {
    Evidence {
        citation: doc.citation.clone(),
        field: span.field,
        start: span.start,
        end: span.end,
        quote: span.text.to_owned(),
        bridge,
    }
}

pub(super) fn answer(docs: &[Document<'_>], query: &str, limit: usize) -> Answer {
    let terms = terms(query);
    let mut answer = Answer {
        text: String::new(),
        evidence: Vec::new(),
        abstained: true,
    };
    if terms.is_empty() || limit == 0 {
        return answer;
    }

    // Keep the most relevant passage, then seek a second document with a
    // typed mention inside both quoted spans. Never bridge by substring.
    let mut best = None;
    let mut best_score = (0, false, i32::MIN);
    for (index, doc) in docs.iter().enumerate() {
        for passage in spans(doc) {
            let relevance = score(passage.text, &terms);
            let rank = (relevance, passage.field == "text", doc.weight);
            if relevance > 0 && rank > best_score {
                best_score = rank;
                best = Some((index, passage));
            }
        }
    }
    let Some((index, first)) = best else {
        return answer;
    };
    let anchors = graph::entities("", first.text);
    let mut related = None;
    let mut rank = (0, i32::MIN);
    if limit > 1
        && anchors
            .iter()
            .any(|e| e.kind != graph::EntityKind::Document)
    {
        for (i, doc) in docs.iter().enumerate() {
            if i == index {
                continue;
            }
            let shared: BTreeSet<_> = graph::entities(doc.title, doc.text)
                .intersection(&anchors)
                .filter(|e| e.kind != graph::EntityKind::Document)
                .cloned()
                .collect();
            if shared.is_empty() {
                continue;
            }
            for span in spans(doc) {
                let relevance = (score(span.text, &terms), doc.weight);
                if relevance <= rank {
                    continue;
                }
                if let Some(entity) = graph::entities("", span.text).intersection(&shared).next() {
                    rank = relevance;
                    related = Some((i, span, entity.name.clone()));
                }
            }
        }
    }
    let bridge = related.as_ref().map(|(_, _, name)| name.clone());
    answer.evidence.push(evidence(&docs[index], &first, bridge));
    if let Some((i, span, name)) = related {
        answer.evidence.push(evidence(&docs[i], &span, Some(name)));
    }
    answer.text = answer
        .evidence
        .iter()
        .map(|e| e.quote.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    answer.abstained = false;
    answer
}
