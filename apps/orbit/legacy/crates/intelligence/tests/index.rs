use intelligence::{
    Access::Editor, Batch, Embedder, EmbeddingIndex, Error, Hit, Host, Scope::*, Sources, Teams,
};
use std::cell::RefCell;

const DIRECTORY: &str = r#"{"a":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;
const A: &str = "Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[derive(Default)]
struct Recording {
    calls: RefCell<Vec<String>>,
    reverse: bool,
}

impl Recording {
    fn calls(&self) -> Vec<String> {
        self.calls.take()
    }
}

impl Embedder for Recording {
    fn embed(&self, text: &str) -> Result<Vec<f32>, Error> {
        self.calls.borrow_mut().push(text.into());
        Ok(match text.split_once('\n').map(|(_, body)| body) {
            Some("orchid") => vec![3., 0.],
            Some("granite") => vec![30., 40.],
            _ if self.reverse => vec![0., 1.],
            _ => vec![1., 0.],
        })
    }
}

#[test]
fn reuses_documents_across_queries_and_separates_model_versions() -> Result<(), Error> {
    let mut host = Host::open(DIRECTORY, "{}")?;
    let mut session = host.connect(A)?;
    session.remember("first", "orchid")?;
    session.remember("second", "granite")?;
    let mut teams = Teams::open("{}")?;
    let brain = host.brain(A, &mut teams)?;
    let sources = Sources::open("{}")?;
    let mut index = EmbeddingIndex::new(4);
    let forward = Recording::default();
    let reverse = Recording {
        reverse: true,
        ..Recording::default()
    };

    for (query, model_id, model, expected_top, expected_calls) in [
        (
            "flower",
            "forward",
            &forward,
            "first",
            vec!["flower", "first\norchid", "second\ngranite"],
        ),
        ("petal", "forward", &forward, "first", vec!["petal"]),
        (
            "stone",
            "reverse",
            &reverse,
            "second",
            vec!["stone", "first\norchid", "second\ngranite"],
        ),
        ("bloom", "forward", &forward, "first", vec!["bloom"]),
    ] {
        let results = brain.retrieve_indexed(
            &sources,
            &[Personal],
            query,
            2,
            (model_id, model),
            &mut index,
        )?;
        assert!(matches!(&results[0].hit, Hit::Personal(note) if note.key == expected_top));
        assert_eq!(results[0].semantic_rank, Some(1));
        assert_eq!(model.calls(), expected_calls);
    }
    Ok(())
}

#[test]
fn refreshes_changed_content_and_discards_removed_or_hidden_documents() -> Result<(), Error> {
    let host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    teams.set_access("work", "a", Some(Editor))?;
    let mut sources = Sources::open("{}")?;
    sources.set_access("docs", "a", Some(Editor))?;
    let scope = Team("work");
    let brain = host.brain(A, &mut teams)?;
    let model = Recording::default();
    let mut index = EmbeddingIndex::new(8);

    for (generation, documents, expected_calls) in [
        (
            1,
            &[
                ("change.md", "orchid"),
                ("keep.md", "orchid"),
                ("remove.md", "granite"),
            ][..],
            vec![
                "flower",
                "change.md\norchid",
                "keep.md\norchid",
                "remove.md\ngranite",
            ],
        ),
        (
            2,
            &[("change.md", "granite"), ("keep.md", "orchid")][..],
            vec!["flower", "change.md\ngranite"],
        ),
        (
            3,
            &[
                ("change.md", "granite"),
                ("keep.md", "orchid"),
                ("remove.md", "granite"),
            ][..],
            vec!["flower", "remove.md\ngranite"],
        ),
    ] {
        brain.refresh(
            &mut sources,
            scope,
            "docs",
            generation,
            Batch::documents(documents)?,
        )?;
        let results = brain.retrieve_indexed(
            &sources,
            &[scope],
            "flower",
            8,
            ("model", &model),
            &mut index,
        )?;
        assert_eq!(results.len(), documents.len());
        assert!(matches!(results[0].hit, Hit::Imported { generation: g, .. } if g == generation));
        assert_eq!(model.calls(), expected_calls);
    }

    sources.set_access("docs", "a", None)?;
    assert!(
        brain
            .retrieve_indexed(
                &sources,
                &[scope],
                "flower",
                8,
                ("model", &model),
                &mut index
            )?
            .is_empty()
    );
    assert!(model.calls().is_empty());
    sources.set_access("docs", "a", Some(Editor))?;
    assert_eq!(
        brain
            .retrieve_indexed(
                &sources,
                &[scope],
                "flower",
                8,
                ("model", &model),
                &mut index
            )?
            .len(),
        3
    );
    assert_eq!(model.calls().len(), 4);

    teams.set_access("work", "a", None)?;
    let brain = host.brain(A, &mut teams)?;
    let denied = brain.retrieve_indexed(
        &sources,
        &[Personal, scope],
        "flower",
        8,
        ("model", &model),
        &mut index,
    );
    assert!(matches!(denied, Err(Error::Unauthorized)));
    assert!(model.calls().is_empty());
    teams.set_access("work", "a", Some(Editor))?;
    assert_eq!(
        host.brain(A, &mut teams)?
            .retrieve_indexed(
                &sources,
                &[scope],
                "flower",
                8,
                ("model", &model),
                &mut index
            )?
            .len(),
        3
    );
    assert_eq!(model.calls().len(), 4);
    Ok(())
}

#[test]
fn scores_documents_that_do_not_fit_in_the_index() -> Result<(), Error> {
    let mut host = Host::open(DIRECTORY, "{}")?;
    let mut session = host.connect(A)?;
    session.remember("first", "granite")?;
    session.remember("second", "orchid")?;
    let mut teams = Teams::open("{}")?;
    let brain = host.brain(A, &mut teams)?;
    let sources = Sources::open("{}")?;
    let model = Recording::default();
    let mut index = EmbeddingIndex::new(1);

    for query in ["flower", "petal"] {
        let results = brain.retrieve_indexed(
            &sources,
            &[Personal],
            query,
            1,
            ("model", &model),
            &mut index,
        )?;
        assert_eq!(results.len(), 1);
        assert!(matches!(&results[0].hit, Hit::Personal(note) if note.key == "second"));
    }
    let calls = model.calls();
    assert_eq!(calls.iter().filter(|text| text.contains('\n')).count(), 3);
    Ok(())
}
