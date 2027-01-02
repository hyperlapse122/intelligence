use intelligence::{Command, Effect, End, Error, Host, Status};
use serde_json::{Value, json};

const DIRECTORY: &str = r#"{"a":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;
const AUTH: &str = "Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn start() -> Host {
    let mut host = Host::open(DIRECTORY, "{}").unwrap();
    let mut s = host.connect(AUTH).unwrap();
    s.schedule("s", "job", "Prepare a report", 1).unwrap();
    s.next("s", 1).unwrap();
    host
}
fn call(name: &str, args: Value) -> Command {
    Command::Model {
        reply: End::Answered(json!({"tool_calls":[{"id":"a","type":"function","function":{"name":name,"arguments":args.to_string()}}]})).into(),
    }
}
fn answer(text: &str) -> Command {
    Command::Model {
        reply: End::Answered(json!({"content":text})).into(),
    }
}

#[test]
fn assistant_recovers_a_pending_booking() -> Result<(), Error> {
    let mut host = start();
    host.connect(AUTH)?.apply(
        "s",
        "job",
        0,
        call(
            "mcp_call",
            json!({"server":"desk","tool":"reserve","input":"{}"}),
        ),
    )?;
    let mut restored = Host::open(DIRECTORY, &host.snapshot().unwrap())?;
    let s = restored.connect(AUTH)?;
    assert!(matches!(s.get("s", "job")?.run.status, Status::Approval));
    let action = s.get("s", "job")?.run.pending_action().unwrap();
    assert_eq!(action.arguments["tool"], "reserve");
    let mut provider = Vec::new();
    let dispatch = |host: &mut Host, ledger: &mut Vec<String>| -> Result<String, Error> {
        host.connect(AUTH)?.apply("s", "job", 1, Command::Approve)?;
        let saved = host.snapshot().unwrap();
        ledger.push(format!("confirmed #{}", ledger.len() + 42));
        Ok(saved)
    };
    let checkpoint = dispatch(&mut restored, &mut provider)?;
    let mut reopened = Host::open(DIRECTORY, &checkpoint)?;
    for _ in 0..2 {
        assert_eq!(dispatch(&mut reopened, &mut provider), Err(Error::Conflict));
    }
    let mut s = reopened.connect(AUTH)?;
    assert!(s.get("s", "job")?.run.effect().is_none());
    assert!(s.apply("s", "job", 2, Command::Retry).is_err());
    assert_eq!(provider, ["confirmed #42"]);
    s.apply(
        "s",
        "job",
        2,
        Command::Receipt {
            output: provider[0].clone(),
        },
    )?;
    assert_eq!(
        s.apply("s", "job", 2, Command::Cancel),
        Err(Error::Conflict)
    );
    Ok(())
}

#[test]
fn research_resumes_after_search_timeout() -> Result<(), Error> {
    let mut host = start();
    let mut s = host.connect(AUTH)?;
    s.apply("s", "job", 0, call("search", json!({"query":"coral"})))?;
    s.apply(
        "s",
        "job",
        1,
        Command::Fail {
            error: "timeout".into(),
        },
    )?;
    let mut restored = Host::open(DIRECTORY, &host.snapshot().unwrap())?;
    let mut s = restored.connect(AUTH)?;
    s.apply("s", "job", 2, Command::Retry)?;
    assert!(
        matches!(s.get("s","job")?.run.effect(),Some(Effect::Tool{arguments,..}) if arguments["query"]=="coral")
    );
    Ok(())
}

#[test]
fn coding_freeze_cancels_a_pending_patch() -> Result<(), Error> {
    let mut host = start();
    let mut s = host.connect(AUTH)?;
    s.apply(
        "s",
        "job",
        0,
        call(
            "file_write",
            json!({"path":"lib.rs","value":"patch","revision":"1"}),
        ),
    )?;
    s.apply("s", "job", 1, Command::Cancel)?;
    assert_eq!(
        s.apply("s", "job", 1, Command::Approve),
        Err(Error::Conflict)
    );
    assert!(s.get("s", "job")?.run.effect().is_none());
    assert!(s.apply("s", "job", 2, answer("Patch applied")).is_err());
    Ok(())
}

#[test]
fn automation_deduplicates_one_occurrence() -> Result<(), Error> {
    let mut host = start();
    let mut s = host.connect(AUTH)?;
    for _ in 0..2 {
        s.schedule("feed", "evt", "summarize", 5)?;
    }
    assert!(s.next("feed", 4)?.is_none());
    s.next("feed", 5)?;
    s.apply("feed", "evt", 0, answer("done"))?;
    assert!(s.next("feed", 6)?.is_none());
    Ok(())
}

#[test]
fn delegation_bounds_recursion_and_returns_the_finding() -> Result<(), Error> {
    let mut host = start();
    let mut s = host.connect(AUTH)?;
    let child = call("delegate", json!({"goal":"verify date"}));
    s.apply("s", "job", 0, child.clone())?;
    s.apply("s", "job", 1, child)?;
    assert!(matches!(s.get("s", "job")?.run.status, Status::Failed(_)));
    s.apply("s", "job", 2, Command::Retry)?;
    s.apply("s", "job", 3, answer("April 5"))?;
    assert!(
        matches!(s.get("s","job")?.run.effect(),Some(Effect::Model{body}) if body["messages"][3]["content"]=="April 5")
    );
    Ok(())
}

#[test]
fn personalized_chat_retrieves_a_preference() -> Result<(), Error> {
    let mut host = start();
    let mut s = host.connect(AUTH)?;
    s.remember("locale", "Korean")?;
    s.apply(
        "s",
        "job",
        0,
        call("memory_search", json!({"query":"locale"})),
    )?;
    s.storage_step("s", "job", 1)?;
    assert!(
        matches!(s.get("s","job")?.run.effect(),Some(Effect::Model{body}) if body["messages"][3]["content"].as_str().unwrap().contains("Korean"))
    );
    Ok(())
}

#[test]
fn restart_discovers_waits_without_spinning_on_their_followers() -> Result<(), Error> {
    let mut host = start();
    let mut s = host.connect(AUTH)?;
    s.apply(
        "s",
        "job",
        0,
        call("ask_user", json!({"question":"Which date?"})),
    )?;
    s.schedule("s", "after", "follow up", 2)?;
    s.schedule("other", "later", "daily report", 8)?;
    s.schedule("other", "early", "cancelled", 3)?;
    s.withdraw("other", "early")?;
    let mut host = Host::open(DIRECTORY, &host.snapshot().unwrap())?;
    let mut s = host.connect(AUTH)?;
    assert_eq!(s.next_wake(), Some(8));
    let waiting = s
        .pending()
        .find(|p| matches!(p.status, Some(Status::Approval)))
        .unwrap();
    assert_eq!(
        (waiting.session, waiting.operation, waiting.version),
        ("s", "job", 1)
    );
    s.apply("s", "job", 1, Command::Cancel)?;
    assert_eq!(s.next_wake(), Some(2));
    assert_eq!(s.next("s", 8)?.unwrap().operation, "after");
    assert_eq!(s.next("other", 8)?.unwrap().operation, "later");
    assert_eq!(s.next_wake(), None);
    Ok(())
}

#[test]
fn reset_excludes_old_answers_but_keeps_operation_deduplication() -> Result<(), Error> {
    let mut host = start();
    let mut s = host.connect(AUTH)?;
    assert_eq!(s.reset_context("s"), Err(Error::Conflict));
    s.apply("s", "job", 0, answer("old preference: cyan"))?;
    s.schedule("s", "later", "Which color?", 2)?;
    s.reset_context("s")?;
    let mut host = Host::open(DIRECTORY, &host.snapshot().unwrap())?;
    let mut s = host.connect(AUTH)?;
    s.schedule("s", "job", "Prepare a report", 1)?;
    let work = s.next("s", 2)?.unwrap();
    assert_eq!(work.operation, "later");
    let Some(Effect::Model { body }) = work.run.effect() else {
        panic!()
    };
    assert_eq!(body["messages"][1]["content"], "Which color?");
    Ok(())
}

#[test]
fn partial_failure_retries_only_the_unfinished_read() -> Result<(), Error> {
    let mut host = start();
    let mut s = host.connect(AUTH)?;
    let mut message = json!({"tool_calls":[]});
    for (id, name, args) in [
        (
            "a",
            "github_issue",
            json!({"title":"issue","body":"details"}),
        ),
        ("b", "search", json!({"query":"related"})),
    ] {
        message["tool_calls"].as_array_mut().unwrap().push(json!({"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}}));
    }
    let reply = End::Answered(message).into();
    s.apply("s", "job", 0, Command::Model { reply })?;
    s.apply("s", "job", 1, Command::Approve)?;
    s.apply(
        "s",
        "job",
        2,
        Command::Receipt {
            output: "opened #7".into(),
        },
    )?;
    s.apply(
        "s",
        "job",
        3,
        Command::Fail {
            error: "unavailable".into(),
        },
    )?;
    assert!(s.apply("s", "job", 4, answer("all complete")).is_err());
    s.apply("s", "job", 4, Command::Retry)?;
    assert!(matches!(s.get("s","job")?.run.effect(),Some(Effect::Tool{name,..}) if name=="search"));
    Ok(())
}
