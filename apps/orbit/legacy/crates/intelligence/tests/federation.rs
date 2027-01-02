use intelligence::{Access, Error, Hit, Host, Scope::*, Teams};

const DIRECTORY: &str =
    r#"{"a":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","b":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#;
const A: &str = "Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "Bearer bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[test]
fn shared_notes_do_not_share_private_work() -> Result<(), Error> {
    let mut host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    teams.set_access("a", "a", Some(Access::Editor))?;
    teams.set_access("a", "b", Some(Access::Reader))?;
    let mut alice = host.connect(A)?;
    alice.remember("launch", "private")?;
    alice.schedule("life", "call", "call dentist", 50)?;
    let mut brain = host.brain(A, &mut teams)?;
    assert_eq!(brain.put_team("a", "launch", 0, "shared"), Ok(1));
    assert_eq!(
        brain.put_team("a", "launch", 0, "stale"),
        Err(Error::Conflict)
    );
    let hits = brain.search(&[Personal, Team("a"), Team("a")], "launch", 64)?;
    assert!(
        matches!(hits.as_slice(), [Hit::Personal(note), Hit::Team {team:"a",key:"launch",value:"shared",revision:1,author:"a"}] if note.value == "private")
    );
    assert!(matches!(
        brain.search(&[Team("a")], "launch", 1)?.as_slice(),
        [Hit::Team {
            value: "shared",
            ..
        }]
    ));
    let mut bob = host.brain(B, &mut teams)?;
    assert_eq!(
        bob.put_team("a", "launch", 1, "overwrite"),
        Err(Error::Unauthorized)
    );
    assert!(matches!(
        bob.search(&[Personal, Team("a")], "", 64)?.as_slice(),
        [Hit::Team {
            value: "shared",
            ..
        }]
    ));
    assert!(host.connect(B)?.next("life", 50)?.is_none());
    assert_eq!(
        host.connect(A)?.next("life", 50)?.unwrap().operation,
        "call"
    );
    Ok(())
}

#[test]
fn restore_requires_fresh_grants_and_revocation_precedes_limits() -> Result<(), Error> {
    let mut host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    teams.set_access("team", "a", Some(Access::Editor))?;
    host.brain(A, &mut teams)?
        .put_team("team", "key", 0, "old")?;
    let mut teams = Teams::open(&teams.snapshot().unwrap())?;
    assert!(matches!(
        host.brain(A, &mut teams)?.search(&[Team("team")], "", 1),
        Err(Error::Unauthorized)
    ));
    teams.set_access("team", "b", Some(Access::Editor))?;
    assert_eq!(
        host.brain(B, &mut teams)?.put_team("team", "key", 1, "new"),
        Ok(2)
    );
    assert!(matches!(
        host.brain(B, &mut teams)?
            .search(&[Team("team")], "new", 1)?
            .as_slice(),
        [Hit::Team {
            author: "b",
            revision: 2,
            ..
        }]
    ));
    teams.set_access("team", "b", None)?;
    host.connect(B)?.remember("key", "private")?;
    let mut bob = host.brain(B, &mut teams)?;
    assert!(matches!(
        bob.search(&[Personal, Team("team")], "", 1),
        Err(Error::Unauthorized)
    ));
    assert_eq!(
        bob.put_team("team", "key", 2, "revoked"),
        Err(Error::Unauthorized)
    );
    Ok(())
}

#[test]
fn team_only_search_respects_selection_order_and_global_limit() -> Result<(), Error> {
    let mut host = Host::open(DIRECTORY, "{}")?;
    host.connect(A)?.remember("private", "match")?;
    let mut teams = Teams::open("{}")?;
    for team in ["first", "second"] {
        teams.set_access(team, "a", Some(Access::Editor))?;
        let mut brain = host.brain(A, &mut teams)?;
        for i in 0..40 {
            brain.put_team(team, &format!("key{i:02}"), 0, "match")?;
        }
    }
    let brain = host.brain(A, &mut teams)?;
    let scopes = [Team("second"), Team("first")];
    let hits = brain.search(&scopes, "match", 100)?;
    assert_eq!(hits.len(), 64);
    assert!(matches!(
        hits[0],
        Hit::Team {
            team: "second",
            key: "key00",
            ..
        }
    ));
    assert!(matches!(
        hits[63],
        Hit::Team {
            team: "first",
            key: "key23",
            ..
        }
    ));
    assert!(brain.search(&scopes, "absent", 1)?.is_empty());
    assert!(brain.search(&[], "", 1)?.is_empty());
    Ok(())
}

#[test]
fn team_editors_cannot_approve_each_others_private_actions() -> Result<(), Error> {
    use intelligence::{Command, End, Status};
    let mut host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    for person in ["a", "b"] {
        teams.set_access("team", person, Some(Access::Editor))?;
    }
    assert!(matches!(
        host.brain("Bearer team", &mut teams),
        Err(Error::Unauthorized)
    ));
    let mut alice = host.connect(A)?;
    alice.schedule("life", "save", "save my preference", 0)?;
    alice.next("life", 0)?;
    let message = serde_json::json!({"tool_calls":[{
        "id":"c","type":"function","function":{"name":"memory_put",
        "arguments":r#"{"key":"preference","value":"private"}"#}
    }]});
    let reply = End::Answered(message).into();
    alice.apply("life", "save", 0, Command::Model { reply })?;
    assert_eq!(
        host.connect(B)?.apply("life", "save", 1, Command::Approve),
        Err(Error::Missing)
    );
    let mut alice = host.connect(A)?;
    assert!(matches!(
        alice.get("life", "save")?.run.status,
        Status::Approval
    ));
    alice.apply("life", "save", 1, Command::Approve)?;
    Ok(())
}
