use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::{Citation, Document};

const MAX_BYTES: usize = 256 * 1024;
const MAX_MENTIONS: usize = 128;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub enum EntityKind {
    Person,
    Project,
    Document,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Entity {
    pub kind: EntityKind,
    pub name: String,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub enum Field {
    Title,
    Text,
}

/// Byte offsets are relative to the original UTF-8 field, with an exclusive end.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Span {
    pub field: Field,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Mention {
    pub entity: Entity,
    pub citation: Citation,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum RelationshipKind {
    CoMention,
    Owner,
    Assignee,
}

#[derive(Clone, Debug, Serialize)]
pub struct Relationship {
    pub from: Entity,
    pub to: Entity,
    pub kind: RelationshipKind,
    pub citation: Citation,
    pub from_span: Span,
    pub to_span: Span,
    pub label_span: Option<Span>,
}

#[derive(Debug, Serialize)]
pub struct Graph {
    pub truncated: bool,
    pub entities: Vec<Entity>,
    pub mentions: Vec<Mention>,
    pub relationships: Vec<Relationship>,
}

#[derive(Clone)]
struct Found {
    entity: Entity,
    span: Span,
    claim: Option<RelationshipKind>,
    label_span: Option<Span>,
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

fn word_end(s: &str, start: usize) -> usize {
    start
        + s[start..]
            .char_indices()
            .take_while(|(_, c)| word_char(*c))
            .map(|(i, c)| i + c.len_utf8())
            .last()
            .unwrap_or(0)
}

fn add(
    found: &mut Vec<Found>,
    kind: EntityKind,
    s: &str,
    field: Field,
    start: usize,
    end: usize,
    claim: Option<RelationshipKind>,
) {
    if start < end && end - start <= 512 && found.len() < MAX_MENTIONS {
        found.push(Found {
            entity: Entity {
                kind,
                name: s[start..end].to_owned(),
            },
            span: Span { field, start, end },
            claim,
            label_span: None,
        });
    }
}

fn scan(s: &str, field: Field, found: &mut Vec<Found>) {
    let mut limit = s.len().min(MAX_BYTES);
    while !s.is_char_boundary(limit) {
        limit -= 1;
    }
    let s = &s[..limit];
    let mut i = 0;
    let mut wiki_closed = true;
    while i < s.len() && found.len() < MAX_MENTIONS {
        let tail = &s[i..];
        if wiki_closed && tail.starts_with("[[") {
            if let Some(end) = tail[2..].find("]]") {
                add(
                    found,
                    EntityKind::Document,
                    s,
                    field,
                    i + 2,
                    i + 2 + end,
                    None,
                );
                i += end + 4;
                continue;
            }
            wiki_closed = false;
        }
        let c = tail.chars().next().unwrap();
        if (c == '@' || c == '#') && (i == 0 || !s[..i].chars().next_back().is_some_and(word_char))
        {
            let start = i + 1;
            let end = word_end(s, start);
            add(
                found,
                if c == '@' {
                    EntityKind::Person
                } else {
                    EntityKind::Project
                },
                s,
                field,
                start,
                end,
                None,
            );
            if end > start {
                i = end;
                continue;
            }
        }
        if i == 0 || !s[..i].chars().next_back().is_some_and(word_char) {
            let prefixes = [
                ("Project", EntityKind::Project, None),
                ("project", EntityKind::Project, None),
                ("프로젝트", EntityKind::Project, None),
                ("Owner", EntityKind::Person, Some(RelationshipKind::Owner)),
                ("owner", EntityKind::Person, Some(RelationshipKind::Owner)),
                (
                    "Assignee",
                    EntityKind::Person,
                    Some(RelationshipKind::Assignee),
                ),
                (
                    "assignee",
                    EntityKind::Person,
                    Some(RelationshipKind::Assignee),
                ),
                (
                    "담당자",
                    EntityKind::Person,
                    Some(RelationshipKind::Assignee),
                ),
                ("소유자", EntityKind::Person, Some(RelationshipKind::Owner)),
            ];
            for (prefix, kind, claim) in prefixes {
                if let Some(rest) = tail.strip_prefix(prefix)
                    && rest
                        .chars()
                        .next()
                        .is_some_and(|c| (c.is_whitespace() && c != '\n' && c != '\r') || c == ':')
                {
                    let skip = rest.len()
                        - rest
                            .trim_start_matches(|c: char| {
                                (c.is_whitespace() && c != '\n' && c != '\r') || c == ':'
                            })
                            .len();
                    let mut start = i + prefix.len() + skip;
                    if s[start..].starts_with('@') {
                        start += 1;
                    }
                    let end = word_end(s, start);
                    // Roles are fields, not free-form claims about a nearby name.
                    if claim.is_some() {
                        let after = s[end..].trim_start_matches([' ', '\t']);
                        let boundary = after.is_empty()
                            || after.starts_with([',', ';', '\r', '\n', '|'])
                            || after.strip_prefix('.').is_some_and(|rest| {
                                rest.is_empty() || rest.starts_with(char::is_whitespace)
                            });
                        if !rest.trim_start().starts_with(':')
                            || !boundary
                            || matches!(
                                s[start..end].to_lowercase().as_str(),
                                "none" | "unknown" | "unassigned" | "없음" | "미정"
                            )
                        {
                            continue;
                        }
                    }
                    let previous_len = found.len();
                    add(found, kind, s, field, start, end, claim);
                    if claim.is_some() && found.len() > previous_len {
                        found.last_mut().unwrap().label_span = Some(Span {
                            field,
                            start: i,
                            end: i + prefix.len(),
                        });
                    }
                    if end > start {
                        i = end;
                        break;
                    }
                }
            }
            if i > s.len() - tail.len() {
                continue;
            }
        }
        i += c.len_utf8();
    }
}

fn extract(title: &str, text: &str) -> Vec<Found> {
    let mut found = Vec::new();
    // A title identifies the document itself, providing an endpoint for explicit claims.
    if !title.is_empty() && title.len() <= MAX_BYTES {
        add(
            &mut found,
            EntityKind::Document,
            title,
            Field::Title,
            0,
            title.len(),
            None,
        );
    }
    scan(title, Field::Title, &mut found);
    scan(text, Field::Text, &mut found);
    found
}

pub(super) fn located(title: &str, text: &str) -> BTreeMap<Entity, Span> {
    extract(title, text)
        .into_iter()
        .filter(|f| f.entity.kind != EntityKind::Document)
        .map(|f| (f.entity, f.span))
        .collect()
}

pub(super) fn entities(title: &str, text: &str) -> BTreeSet<Entity> {
    extract(title, text).into_iter().map(|f| f.entity).collect()
}

pub(super) fn build(docs: &[Document<'_>]) -> Graph {
    let mut truncated = false;
    let mut all = BTreeSet::new();
    let mut mentions = Vec::new();
    let mut relationships = Vec::new();
    for doc in docs {
        let found = extract(doc.title, doc.text);
        truncated |=
            found.len() == MAX_MENTIONS || doc.title.len() > 512 || doc.text.len() > MAX_BYTES;
        let mut first = BTreeMap::<Entity, Span>::new();
        for item in &found {
            all.insert(item.entity.clone());
            first
                .entry(item.entity.clone())
                .or_insert_with(|| item.span.clone());
            mentions.push(Mention {
                entity: item.entity.clone(),
                citation: doc.citation.clone(),
                span: item.span.clone(),
            });
        }
        let entries: Vec<_> = first.iter().collect();
        for (i, (from, from_span)) in entries.iter().enumerate() {
            for (to, to_span) in entries.iter().skip(i + 1) {
                if relationships.len() >= 4096 {
                    truncated = true;
                    break;
                }
                relationships.push(Relationship {
                    from: (*from).clone(),
                    to: (*to).clone(),
                    kind: RelationshipKind::CoMention,
                    citation: doc.citation.clone(),
                    from_span: (*from_span).clone(),
                    to_span: (*to_span).clone(),
                    label_span: None,
                });
            }
        }
        if let Some(document) = found.first().filter(|f| {
            f.entity.kind == EntityKind::Document
                && f.span.field == Field::Title
                && f.span.start == 0
                && f.span.end == doc.title.len()
        }) {
            for item in &found {
                if let Some(kind) = item.claim {
                    relationships.push(Relationship {
                        from: document.entity.clone(),
                        to: item.entity.clone(),
                        kind,
                        citation: doc.citation.clone(),
                        from_span: document.span.clone(),
                        to_span: item.span.clone(),
                        label_span: item.label_span.clone(),
                    });
                }
            }
        }
    }
    Graph {
        truncated,
        entities: all.into_iter().collect(),
        mentions,
        relationships,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_multilingual_entities_and_exact_byte_spans() {
        let text = "담당자: @민수, Owner: Alice; 프로젝트 아틀라스, Project Atlas, #launch and [[설계 문서]]";
        let found = extract("Plan", text);
        for (kind, name) in [
            (EntityKind::Person, "민수"),
            (EntityKind::Person, "Alice"),
            (EntityKind::Project, "아틀라스"),
            (EntityKind::Project, "Atlas"),
            (EntityKind::Project, "launch"),
            (EntityKind::Document, "설계 문서"),
        ] {
            let item = found
                .iter()
                .find(|item| item.entity.kind == kind && item.entity.name == name)
                .unwrap();
            assert_eq!(&text[item.span.start..item.span.end], name);
        }
        assert!(found.iter().any(
            |item| item.entity.name == "민수" && item.claim == Some(RelationshipKind::Assignee)
        ));
        assert!(
            found
                .iter()
                .any(|item| item.entity.name == "Alice"
                    && item.claim == Some(RelationshipKind::Owner))
        );
    }
}
