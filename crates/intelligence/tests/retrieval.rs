use intelligence::{Access::Editor, Batch, Embedder, Error, Hit, Host, Scope::*, Sources, Teams};

const DIRECTORY: &str = r#"{"a":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;
const A: &str = "Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

struct Vectors<F>(F);

impl<F: Fn(&str) -> Vec<f32>> Embedder for Vectors<F> {
    fn embed(&self, text: &str) -> Result<Vec<f32>, Error> {
        Ok(self.0(text))
    }
}

fn flowers(text: &str) -> Vec<f32> {
    if text.contains("flower") || text.contains("orchid") {
        vec![1., 0.]
    } else {
        vec![0., 1.]
    }
}

#[test]
fn ranks_the_entire_collection_before_capping_results() -> Result<(), Error> {
    let host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    teams.set_access("work", "a", Some(Editor))?;
    let mut brain = host.brain(A, &mut teams)?;
    for i in 0..64 {
        brain.put_team("work", &format!("entry{i:02}"), 0, "launch")?;
    }
    brain.put_team("work", "launch", 0, "details")?;
    brain.put_team("work", "plants", 0, "orchid")?;
    let sources = Sources::open("{}")?;
    let scopes = [Team("work")];
    let hits = brain.retrieve(&sources, &scopes, "launch", 100, None)?;
    assert_eq!(hits.len(), 64);
    assert!(matches!(hits[0].hit, Hit::Team { key: "launch", .. }));
    let hits = brain.retrieve(&sources, &scopes, "flower", 1, Some(&Vectors(flowers)))?;
    assert_eq!(hits.len(), 1);
    assert!(matches!(hits[0].hit, Hit::Team { key: "plants", .. }));
    assert_eq!(hits[0].lexical_rank, None);
    assert_eq!(hits[0].semantic_rank, Some(1));
    assert!(hits[0].score > 0.);
    Ok(())
}

#[test]
fn tied_notes_keep_the_same_order_across_scope_permutations() -> Result<(), Error> {
    let host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    for team in ["one", "two"] {
        teams.set_access(team, "a", Some(Editor))?;
        host.brain(A, &mut teams)?
            .put_team(team, "plan", 0, "launch")?;
    }
    let brain = host.brain(A, &mut teams)?;
    let sources = Sources::open("{}")?;
    let order = |scopes: &[intelligence::Scope<'_>]| -> Result<Vec<_>, Error> {
        Ok(brain
            .retrieve(&sources, scopes, "launch", 3, None)?
            .into_iter()
            .map(|ranked| {
                let Hit::Team { team, .. } = ranked.hit else {
                    panic!("expected team note")
                };
                team.to_owned()
            })
            .collect())
    };
    let forward = order(&[Team("one"), Team("two")])?;
    assert_eq!(forward.len(), 2);
    assert_ne!(forward[0], forward[1]);
    assert_eq!(forward, order(&[Team("two"), Team("one"), Team("two")])?);
    Ok(())
}

#[test]
fn replacing_a_document_discards_its_semantic_evidence() -> Result<(), Error> {
    let host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    let brain = host.brain(A, &mut teams)?;
    let mut sources = Sources::open("{}")?;
    sources.set_access("docs", "a", Some(Editor))?;
    for (generation, body) in [(1, "orchid"), (2, "granite")] {
        brain.refresh(
            &mut sources,
            Personal,
            "docs",
            generation,
            Batch::documents(&[("guide.md", body)])?,
        )?;
        let hits = brain.retrieve(&sources, &[Personal], "flower", 2, Some(&Vectors(flowers)))?;
        if generation == 1 {
            assert_eq!(hits.len(), 1);
            assert!(
                matches!(hits[0].hit, Hit::Imported { generation: 1, item, .. } if item.citation == "guide.md")
            );
        } else {
            assert!(hits.is_empty());
        }
    }
    Ok(())
}

#[test]
fn revoked_content_never_reaches_the_embedder() -> Result<(), Error> {
    let host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    teams.set_access("work", "a", Some(Editor))?;
    let mut sources = Sources::open("{}")?;
    sources.set_access("docs", "a", Some(Editor))?;
    let brain = host.brain(A, &mut teams)?;
    let scope = Team("work");
    brain.refresh(
        &mut sources,
        scope,
        "docs",
        1,
        Batch::documents(&[("guide.md", "orchid")])?,
    )?;
    sources.set_access("docs", "a", None)?;
    let query_only = Vectors(|text: &str| {
        assert_eq!(text, "flower");
        flowers(text)
    });
    assert!(
        brain
            .retrieve(&sources, &[scope], "flower", 1, Some(&query_only))?
            .is_empty()
    );
    teams.set_access("work", "a", None)?;
    let forbidden =
        Vectors(|_: &str| -> Vec<f32> { panic!("embedded before checking team access") });
    assert!(matches!(
        host.brain(A, &mut teams)?.retrieve(
            &sources,
            &[Personal, scope],
            "flower",
            1,
            Some(&forbidden)
        ),
        Err(Error::Unauthorized)
    ));
    Ok(())
}

#[test]
fn malformed_vectors_fail_even_when_lexical_evidence_exists() -> Result<(), Error> {
    let mut host = Host::open(DIRECTORY, "{}")?;
    host.connect(A)?.remember("plan", "launch details")?;
    let mut teams = Teams::open("{}")?;
    let brain = host.brain(A, &mut teams)?;
    let sources = Sources::open("{}")?;
    for invalid in [vec![1.], vec![f32::NAN, 0.]] {
        let vectors = Vectors(|text: &str| {
            if text == "launch" {
                vec![1., 0.]
            } else {
                invalid.clone()
            }
        });
        assert!(matches!(
            brain.retrieve(&sources, &[Personal], "launch", 1, Some(&vectors)),
            Err(Error::Invalid)
        ));
    }
    let zero = Vectors(|_: &str| vec![0., 0.]);
    let hits = brain.retrieve(&sources, &[Personal], "launch", 1, Some(&zero))?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].lexical_rank, Some(1));
    assert_eq!(hits[0].semantic_rank, None);
    Ok(())
}

#[test]
fn combined_evidence_outranks_either_single_match() -> Result<(), Error> {
    let mut host = Host::open(DIRECTORY, "{}")?;
    let mut space = host.connect(A)?;
    space.remember("flower", "taxonomy")?;
    space.remember("garden", "flower meadow")?;
    space.remember("plant", "orchid")?;
    let mut teams = Teams::open("{}")?;
    let brain = host.brain(A, &mut teams)?;
    let sources = Sources::open("{}")?;
    let vectors = Vectors(|text: &str| {
        if text.contains("taxonomy") {
            vec![0., 1.]
        } else if text.contains("meadow") {
            vec![1., 1.]
        } else {
            flowers(text)
        }
    });
    let hits = brain.retrieve(&sources, &[Personal], "flower", 1, Some(&vectors))?;
    assert_eq!(hits.len(), 1);
    assert!(matches!(&hits[0].hit, Hit::Personal(note) if note.key == "garden"));
    assert_eq!(hits[0].lexical_rank, Some(2));
    assert_eq!(hits[0].semantic_rank, Some(2));
    Ok(())
}
