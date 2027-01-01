use intelligence::{
    Access, Batch, Error, Host, Scope, Sources, Teams,
    agent::{Feature, RelationshipKind, Request, Response, Signal, SuggestionKind},
};
const DIRECTORY: &str =
    r#"{"ada":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bo":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#;
const A: &str = "Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "Bearer bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
fn ask(query: &str) -> Request {
    Request::Ask {
        query: query.into(),
        limit: 2,
    }
}
fn all() -> Request {
    Request::Graph {
        query: "".into(),
        limit: 64,
    }
}
fn remember(key: &str, value: &str) -> Request {
    Request::Remember {
        key: key.into(),
        value: value.into(),
        expected: 0,
    }
}

#[test]
fn bridge_quotes_resolve_exactly_and_disappear_on_source_revocation() -> Result<(), Error> {
    let mut host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    let mut sources = Sources::open("{}")?;
    let text = "계획입니다. #Atlas 출시일은 금요일입니다.";
    host.connect(A)?.remember("plan", text)?;
    sources.set_access("mail", "ada", Some(Access::Editor))?;
    host.brain(A, &mut teams)?.refresh(
        &mut sources,
        Scope::Personal,
        "mail",
        3,
        Batch::documents(&[("note.md", "#Atlas 담당자: @민수\n할 일: 점검")])?,
    )?;
    let mut agent = host.agent(A, &mut teams, Scope::Personal, &[])?;
    let Response::Answer(answer) = agent.run(&sources, ask("출시일"))? else {
        panic!()
    };
    assert_eq!(answer.evidence.len(), 2);
    for e in &answer.evidence {
        assert_eq!(e.bridge.as_deref(), Some("Atlas"));
        let Response::Document { text, .. } = agent.run(
            &sources,
            Request::Resolve {
                citation: e.citation.clone(),
            },
        )?
        else {
            panic!()
        };
        assert_eq!(e.quote, text[e.start..e.end]);
    }
    let citation = answer.evidence[1].citation.clone();
    let Response::Graph(graph) = agent.run(&sources, all())? else {
        panic!()
    };
    assert!(
        graph
            .relationships
            .iter()
            .any(|r| r.kind == RelationshipKind::Assignee && r.to.name == "민수")
    );
    sources.set_access("mail", "ada", None)?;
    assert!(matches!(
        agent.run(
            &sources,
            Request::Resolve {
                citation: citation.clone()
            }
        ),
        Err(Error::Missing)
    ));
    assert!(matches!(
        agent.run(
            &sources,
            Request::Feedback {
                citation,
                signal: Signal::Useful
            }
        ),
        Err(Error::Missing)
    ));
    let Response::Answer(answer) = agent.run(&sources, ask("출시일"))? else {
        panic!()
    };
    assert_eq!(answer.evidence.len(), 1);
    let Response::Graph(graph) = agent.run(&sources, all())? else {
        panic!()
    };
    assert!(!graph.entities.iter().any(|e| e.name == "민수"));
    assert!(
        matches!(agent.run(&sources,Request::Recommend{limit:4})?,Response::Suggestions(rows) if rows.is_empty())
    );
    Ok(())
}

#[test]
fn team_preferences_are_per_reader_and_never_import_personal_memory() -> Result<(), Error> {
    let mut host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    let sources = Sources::open("{}")?;
    let team = Scope::Team("dev");
    teams.set_access("dev", "ada", Some(Access::Editor))?;
    teams.set_access("dev", "bo", Some(Access::Reader))?;
    host.connect(A)?.remember("private", "TODO: dentist")?;
    let mut agent = host.agent(A, &mut teams, team, &[])?;
    agent.run(&sources, remember("alpha", "Project Orion launch"))?;
    agent.run(&sources, remember("beta", "Project Orion budget"))?;
    let Response::Answer(answer) = agent.run(&sources, ask("launch"))? else {
        panic!()
    };
    let seed = answer.evidence[0].citation.clone();
    agent.run(
        &sources,
        Request::Feedback {
            citation: seed.clone(),
            signal: Signal::Useful,
        },
    )?;
    let snapshot = host.snapshot().unwrap();
    assert!(!snapshot.contains("Orion"));
    let mut host = Host::open(DIRECTORY, &snapshot)?;
    let mut agent = host.agent(A, &mut teams, team, &[])?;
    let Response::Suggestions(s) = agent.run(&sources, Request::Recommend { limit: 4 })? else {
        panic!()
    };
    assert_eq!(s.len(), 1);
    assert!(matches!(s[0].kind, SuggestionKind::RelatedDocument));
    assert_eq!(s[0].supporting_citation.as_ref(), Some(&seed));
    assert_eq!(s[0].citation.id, "beta");
    agent.run(
        &sources,
        Request::Feedback {
            citation: s[0].citation.clone(),
            signal: Signal::Dismiss,
        },
    )?;
    assert!(
        matches!(agent.run(&sources,Request::Recommend{limit:4})?,Response::Suggestions(rows) if rows.is_empty())
    );
    let mut reader = host.agent(B, &mut teams, team, &[])?;
    assert!(
        matches!(reader.run(&sources,Request::Recommend{limit:4})?,Response::Suggestions(rows) if rows.is_empty())
    );
    assert!(matches!(
        reader.run(&sources, remember("new", "blocked")),
        Err(Error::Unauthorized)
    ));
    teams.set_access("dev", "ada", None)?;
    assert!(matches!(
        host.agent(A, &mut teams, team, &[])?.run(&sources, all()),
        Err(Error::Unauthorized)
    ));
    assert!(matches!(
        host.agent(A, &mut teams, Scope::Personal, &[])?
            .run(&sources, Request::Resolve { citation: seed }),
        Err(Error::Missing)
    ));
    Ok(())
}

#[test]
fn permission_denials_are_audited_without_questions_or_document_bodies() -> Result<(), Error> {
    let mut host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    let sources = Sources::open("{}")?;
    let mut a = host.agent(A, &mut teams, Scope::Personal, &[Feature::Ask])?;
    assert!(matches!(
        a.run(&sources, ask("private-question")),
        Err(Error::Unauthorized)
    ));
    a.run(&sources, remember("todo", "TODO: renew passport"))?;
    let Response::Suggestions(rows) = a.run(&sources, Request::Recommend { limit: 3 })? else {
        panic!()
    };
    let old = rows[0].citation.clone();
    a.run(
        &sources,
        Request::Forget {
            key: "todo".into(),
            expected: 1,
        },
    )?;
    assert!(matches!(
        a.run(&sources, Request::Resolve { citation: old }),
        Err(Error::Missing)
    ));
    let Response::Audit(events) = a.run(&sources, Request::Audit { after: 0 })? else {
        panic!()
    };
    assert_eq!(events[0].outcome, "denied");
    assert_eq!(events[0].feature, Feature::Ask);
    assert_eq!(events.last().unwrap().outcome, "missing");
    let saved = host.snapshot().unwrap();
    assert!(!saved.contains("private-question") && !saved.contains("passport"));
    assert_eq!(host.connect(A)?.pending().count(), 0);
    Ok(())
}

#[test]
fn substrings_and_negated_roles_are_not_bridges_or_assignments() -> Result<(), Error> {
    let mut host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    let sources = Sources::open("{}")?;
    let mut a = host.agent(A, &mut teams, Scope::Personal, &[])?;
    a.run(
        &sources,
        remember("one", "Project Atlas. The atlasian launch is delayed."),
    )?;
    a.run(
        &sources,
        remember("two", "Project Atlas. Owner: Alice is not the owner."),
    )?;
    let Response::Answer(answer) = a.run(&sources, ask("launch"))? else {
        panic!()
    };
    assert_eq!(answer.evidence.len(), 1);
    assert_eq!(answer.evidence[0].bridge, None);
    assert!(matches!(a.run(&sources,ask("nonexistent"))?,Response::Answer(a) if a.abstained));
    assert!(
        matches!(a.run(&sources,all())?,Response::Graph(g) if !g.relationships.iter().any(|r|r.kind==RelationshipKind::Owner))
    );
    Ok(())
}
