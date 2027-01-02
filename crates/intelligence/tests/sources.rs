use intelligence::{Access::*, Batch, Error, Hit, Host, Scope::*, Sources, Teams};

const DIRECTORY: &str =
    r#"{"a":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","b":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#;
const A: &str = "Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "Bearer bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn docs() -> Result<Batch, Error> {
    Batch::documents(&[("guide.md", "orchid"), ("archive.md", "lily")])
}

#[test]
fn personal_imports_survive_restore_without_grants_and_cannot_be_reassigned() -> Result<(), Error> {
    let host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    let mut sources = Sources::open("{}")?;
    sources.set_access("docs", "a", Some(Editor))?;
    let alice = host.brain(A, &mut teams)?;
    alice.refresh(&mut sources, Personal, "docs", 1, docs()?)?;
    let mut sources = Sources::open(&sources.snapshot().unwrap())?;
    assert!(
        alice
            .search_with_sources(&sources, &[Personal], "", 2)?
            .is_empty()
    );
    for person in ["a", "b"] {
        sources.set_access("docs", person, Some(Editor))?;
    }
    let bob = host.brain(B, &mut teams)?;
    assert!(
        bob.search_with_sources(&sources, &[Personal], "", 2)?
            .is_empty()
    );
    assert_eq!(
        bob.refresh(&mut sources, Personal, "docs", 2, docs()?),
        Err(Error::Unauthorized)
    );
    let alice = host.brain(A, &mut teams)?;
    assert!(matches!(
        alice.search_with_sources(&sources, &[Personal], "orchid", 2)?.as_slice(),
        [Hit::Imported { scope: Personal, source: "docs", generation: 1, item }]
        if item.citation == "guide.md" && item.text == "orchid"
    ));
    Ok(())
}

#[test]
fn replacement_and_deletion_reject_replayed_changes_even_after_restart() -> Result<(), Error> {
    let host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    let brain = host.brain(A, &mut teams)?;
    let mut sources = Sources::open("{}")?;
    sources.set_access("docs", "a", Some(Editor))?;
    let refresh = |s: &mut Sources, n, batch| brain.refresh(s, Personal, "docs", n, batch);
    assert_eq!(refresh(&mut sources, 0, docs()?), Err(Error::Invalid));
    refresh(&mut sources, 1, docs()?)?;
    refresh(&mut sources, 1, docs()?)?;
    let update = || Batch::documents(&[("guide.md", "rose")]);
    assert_eq!(refresh(&mut sources, 1, update()?), Err(Error::Conflict));
    assert_eq!(
        brain
            .search_with_sources(&sources, &[Personal], "", 3)?
            .len(),
        2
    );
    refresh(&mut sources, 2, update()?)?;
    assert!(matches!(
        brain.search_with_sources(&sources, &[Personal], "", 3)?.as_slice(),
        [Hit::Imported { generation: 2, item, .. }] if item.text == "rose"
    ));
    refresh(&mut sources, 3, Batch::documents(&[])?)?;
    let mut sources = Sources::open(&sources.snapshot().unwrap())?;
    sources.set_access("docs", "a", Some(Editor))?;
    assert_eq!(refresh(&mut sources, 2, update()?), Err(Error::Conflict));
    assert_eq!(
        refresh(&mut sources, 4, Batch::github("owner/repo", "[]")?),
        Err(Error::Conflict)
    );
    assert!(
        brain
            .search_with_sources(&sources, &[Personal], "", 3)?
            .is_empty()
    );
    Ok(())
}

#[test]
fn team_and_source_permissions_are_independent() -> Result<(), Error> {
    let host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    let mut sources = Sources::open("{}")?;
    let scope = Team("work");
    teams.set_access("work", "a", Some(Editor))?;
    sources.set_access("docs", "a", Some(Editor))?;
    host.brain(A, &mut teams)?
        .refresh(&mut sources, scope, "docs", 1, docs()?)?;
    for (team, source) in [(Reader, Editor), (Editor, Reader)] {
        teams.set_access("work", "b", Some(team))?;
        sources.set_access("docs", "b", Some(source))?;
        let bob = host.brain(B, &mut teams)?;
        assert_eq!(
            bob.refresh(&mut sources, scope, "docs", 2, docs()?),
            Err(Error::Unauthorized)
        );
        assert!(matches!(
            bob.search_with_sources(&sources, &[Personal, scope, scope], "lily", 3)?
                .as_slice(),
            [Hit::Imported {
                scope: Team("work"),
                ..
            }]
        ));
        sources.set_access("docs", "b", None)?;
        assert!(
            bob.search_with_sources(&sources, &[scope], "", 1)?
                .is_empty()
        );
    }
    teams.set_access("work", "a", None)?;
    assert!(matches!(
        host.brain(A, &mut teams)?
            .search_with_sources(&sources, &[scope], "", 1),
        Err(Error::Unauthorized)
    ));
    Ok(())
}

#[test]
fn search_merges_notes_issues_and_messages_with_citations() -> Result<(), Error> {
    let mut host = Host::open(DIRECTORY, "{}")?;
    host.connect(A)?.remember("note", "launch")?;
    let mut teams = Teams::open("{}")?;
    let brain = host.brain(A, &mut teams)?;
    let mut sources = Sources::open("{}")?;
    let issue = Batch::github(
        "owner/repo",
        r#"[{"number":42,"title":"launch","body":null}]"#,
    )?;
    let message = Batch::slack(
        "acme",
        "C123",
        r#"[{"ts":"1234567890.123456","text":"launch"}]"#,
    )?;
    for (id, batch) in [("issues", issue), ("messages", message)] {
        sources.set_access(id, "a", Some(Editor))?;
        brain.refresh(&mut sources, Personal, id, 1, batch)?;
    }
    let snapshot = sources.snapshot().unwrap();
    let forged = snapshot.replace(
        "https://github.com/owner/repo/issues/42",
        "https://example.org/other",
    );
    assert!(matches!(Sources::open(&forged), Err(Error::Invalid)));
    let mut sources = Sources::open(&snapshot)?;
    for id in ["issues", "messages"] {
        sources.set_access(id, "a", Some(Reader))?;
    }
    assert_eq!(brain.search(&[Personal], "launch", 4)?.len(), 1);
    let hits = brain.search_with_sources(&sources, &[Personal], "launch", 4)?;
    let [
        Hit::Personal(_),
        Hit::Imported { item: issue, .. },
        Hit::Imported { item: message, .. },
    ] = hits.as_slice()
    else {
        panic!("unexpected merged results: {hits:?}");
    };
    assert_eq!(issue.citation, "https://github.com/owner/repo/issues/42");
    assert_eq!(
        message.citation,
        "https://acme.slack.com/archives/C123/p1234567890123456"
    );
    Ok(())
}

#[test]
fn malformed_or_ambiguous_batches_are_rejected() {
    let issue = r#"{"number":1,"title":"one","body":"text"}"#;
    let message = r#"{"ts":"1234567890.123456","text":"hello"}"#;
    for batch in [
        Batch::documents(&[("../secret", "text")]),
        Batch::documents(&[("guide", "a"), ("guide", "b")]),
        Batch::github("owner/repo", "not json"),
        Batch::github("owner/repo", &format!("[{issue},{issue}]")),
        Batch::slack("acme", "C123", r#"[{"ts":"bad","text":"hello"}]"#),
        Batch::slack("acme", "C123", &format!("[{message},{message}]")),
    ] {
        assert_eq!(batch, Err(Error::Invalid));
    }
}
