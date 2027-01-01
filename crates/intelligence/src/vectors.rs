use crate::{Embedder, Error};
use std::collections::HashMap;
use std::io::BufRead;

/// In-memory word2vec text model. Each known token contributes one unit vector
/// to the mean. Text with no known tokens yields a zero vector.
pub struct WordVectors {
    dimensions: usize,
    words: HashMap<String, Vec<f32>>,
}

impl WordVectors {
    /// Read a UTF-8 vocabulary size and dimension count, then one word and
    /// its coordinates per line. Reject duplicate words and zero-length vectors.
    pub fn load(reader: impl BufRead) -> Result<Self, Error> {
        let mut lines = reader.lines();
        let header = lines
            .next()
            .ok_or(Error::Invalid)?
            .map_err(|_| Error::Invalid)?;
        let mut fields = header.split_whitespace();
        let mut size = || {
            fields
                .next()
                .and_then(|field| field.parse::<usize>().ok())
                .filter(|value| *value > 0)
                .ok_or(Error::Invalid)
        };
        let count = size()?;
        let dimensions = size()?;
        if fields.next().is_some() {
            return Err(Error::Invalid);
        }

        let mut words = HashMap::new();
        for line in lines {
            if words.len() == count {
                return Err(Error::Invalid);
            }
            let line = line.map_err(|_| Error::Invalid)?;
            let mut fields = line.split_whitespace();
            let word = fields.next().ok_or(Error::Invalid)?;
            let mut vector = fields
                .map(str::parse::<f32>)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| Error::Invalid)?;
            // Squaring finite f32 values in f64 avoids overflow and underflow.
            let norm = vector
                .iter()
                .map(|&v| f64::from(v).powi(2))
                .sum::<f64>()
                .sqrt();
            if vector.len() != dimensions || !norm.is_finite() || norm == 0.0 {
                return Err(Error::Invalid);
            }
            for value in &mut vector {
                *value = (f64::from(*value) / norm) as f32;
            }
            if words.insert(word.to_owned(), vector).is_some() {
                return Err(Error::Invalid);
            }
        }
        if words.len() != count {
            return Err(Error::Invalid);
        }
        Ok(Self { dimensions, words })
    }
}

impl Embedder for WordVectors {
    fn embed(&self, text: &str) -> Result<Vec<f32>, Error> {
        let mut sum = vec![0.0; self.dimensions];
        let mut count = 0usize;
        for token in text
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|s| !s.is_empty())
        {
            let Some(vector) = self
                .words
                .get(token)
                .or_else(|| self.words.get(&token.to_lowercase()))
            else {
                continue;
            };
            for (total, value) in sum.iter_mut().zip(vector) {
                *total += value;
            }
            count += 1;
        }
        if count > 0 {
            for value in &mut sum {
                *value /= count as f32;
            }
        }
        Ok(sum)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn averages_known_token_occurrences_with_equal_weight() {
        let model = WordVectors::load("2 2\n서울 3 0\ntrain 0 4\n".as_bytes()).unwrap();
        assert_eq!(
            model.embed("서울, Train! unknown 서울").unwrap(),
            [2.0 / 3.0, 1.0 / 3.0]
        );
        assert_eq!(model.embed("unknown").unwrap(), [0.0, 0.0]);
    }

    #[test]
    fn rejects_inconsistent_or_unusable_models() {
        for input in [
            "0 1\n",
            "1 2 extra\na 1 2\n",
            "2 1\na 1\n",
            "1 1\na 1\nb 2\n",
            "2 1\na 1\na 2\n",
            "1 2\na 1\n",
            "1 1\na 0\n",
            "1 1\na NaN\n",
            "1 1\na inf\n",
        ] {
            assert!(
                matches!(WordVectors::load(input.as_bytes()), Err(Error::Invalid)),
                "{input:?}"
            );
        }
    }
}
