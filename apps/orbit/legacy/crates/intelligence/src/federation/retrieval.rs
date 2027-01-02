use super::{Brain, Error, Hit, Scope, Sources};
use std::collections::BTreeSet;

mod index;
pub use index::EmbeddingIndex;

pub trait Embedder {
    fn embed(&self, text: &str) -> Result<Vec<f32>, Error>;
}

#[derive(Debug)]
#[doc = include_str!("../../../../docs/retrieval.md")]
pub struct Ranked<'a> {
    pub hit: Hit<'a>,
    pub score: f64,
    pub lexical_rank: Option<usize>,
    pub semantic_rank: Option<usize>,
}

fn vector(model: &dyn Embedder, text: &str) -> Result<Vec<f64>, Error> {
    let v = model.embed(text)?;
    if v.is_empty() || v.iter().any(|x| !x.is_finite()) {
        return Err(Error::Invalid);
    }
    let norm = v.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>().sqrt();
    Ok(v.into_iter()
        .map(|x| f64::from(x) / norm.max(f64::MIN_POSITIVE))
        .collect())
}

fn text<'a>(hit: &Hit<'a>) -> (&'a str, &'a str) {
    match hit {
        Hit::Personal(note) => (note.key, note.value),
        Hit::Team { key, value, .. } => (key, value),
        Hit::Imported { item, .. } => (&item.title, &item.text),
    }
}

fn ranks(scores: &[f64]) -> Vec<Option<usize>> {
    let mut order: Vec<_> = (0..scores.len()).filter(|&i| scores[i] > 0.).collect();
    order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
    let mut result = vec![None; scores.len()];
    let mut rank = 1;
    for (i, &index) in order.iter().enumerate() {
        if i > 0 && scores[index] != scores[order[i - 1]] {
            rank = i + 1;
        }
        result[index] = Some(rank);
    }
    result
}

impl Brain<'_> {
    pub fn retrieve<'a>(
        &'a self,
        sources: &'a Sources,
        scopes: &[Scope<'_>],
        query: &str,
        limit: usize,
        model: Option<&dyn Embedder>,
    ) -> Result<Vec<Ranked<'a>>, Error> {
        self.retrieve_with(sources, scopes, query, limit, model, None)
    }

    /// Rank authorized candidates with a reusable document embedding index.
    ///
    /// Supply a distinct model identifier for each version or configuration
    /// that can produce different vectors. Queries are embedded on each call.
    pub fn retrieve_indexed<'a>(
        &'a self,
        sources: &'a Sources,
        scopes: &[Scope<'_>],
        query: &str,
        limit: usize,
        model: (&str, &dyn Embedder),
        index: &mut EmbeddingIndex,
    ) -> Result<Vec<Ranked<'a>>, Error> {
        self.retrieve_with(
            sources,
            scopes,
            query,
            limit,
            Some(model.1),
            Some((model.0, index)),
        )
    }

    fn retrieve_with<'a>(
        &'a self,
        sources: &'a Sources,
        scopes: &[Scope<'_>],
        query: &str,
        limit: usize,
        model: Option<&dyn Embedder>,
        mut cache: Option<(&str, &mut EmbeddingIndex)>,
    ) -> Result<Vec<Ranked<'a>>, Error> {
        let query = query.trim();
        if query.is_empty() || query.len() > 4096 {
            return Err(Error::Invalid);
        }
        let mut scopes = scopes.to_vec();
        scopes.sort_unstable();
        let selected = self.search_selected(
            Some(sources),
            &scopes,
            "",
            if limit == 0 { 0 } else { usize::MAX },
        );
        if let Some((_, index)) = &mut cache {
            match &selected {
                Ok(hits) if limit > 0 => index.retain(self.person, hits),
                Err(_) => index.retain(self.person, &[]),
                Ok(_) => {}
            }
        }
        let hits = selected?;
        if hits.is_empty() {
            return Ok(Vec::new());
        }
        let embedding = model.map(|m| vector(m, query)).transpose()?;
        let phrase = query.to_lowercase();
        let terms: BTreeSet<_> = phrase.split_whitespace().collect();
        let mut lexical = Vec::new();
        let mut semantic = Vec::new();
        for hit in &hits {
            let (title, body) = text(hit);
            let heading = title.to_lowercase();
            let content = body.to_lowercase();
            let mut score = 0.;
            for term in &terms {
                if heading.contains(term) {
                    score += 3.;
                }
                if content.contains(term) {
                    score += 1.;
                }
            }
            if heading == phrase {
                score += 6.;
            }
            if content.contains(&phrase) {
                score += 2.;
            }
            lexical.push(score);
            let mut cosine = 0.;
            if let (Some(m), Some(q)) = (model, &embedding) {
                cosine = match &mut cache {
                    Some((model_id, index)) => index.cosine(model_id, m, hit, title, body, q)?,
                    None => {
                        let v = vector(m, &format!("{title}\n{body}"))?;
                        cosine_similarity(q, &v)?
                    }
                };
            }
            semantic.push(cosine);
        }
        let words = ranks(&lexical);
        let meaning = ranks(&semantic);
        let mut results = Vec::new();
        for (i, hit) in hits.into_iter().enumerate() {
            let lexical_rank = words[i];
            let semantic_rank = meaning[i];
            let score = [lexical_rank, semantic_rank]
                .into_iter()
                .flatten()
                .map(|r| 1. / (60. + r as f64))
                .sum();
            if score > 0. {
                results.push(Ranked {
                    hit,
                    score,
                    lexical_rank,
                    semantic_rank,
                });
            }
        }
        results.sort_by(|a, b| b.score.total_cmp(&a.score));
        results.truncate(limit.min(64));
        Ok(results)
    }
}

fn cosine_similarity(query: &[f64], document: &[f64]) -> Result<f64, Error> {
    if document.len() != query.len() {
        return Err(Error::Invalid);
    }
    Ok(query.iter().zip(document).map(|(x, y)| x * y).sum())
}
