use intelligence::{Command, Effect, Error, Host, MemorySource};
use serde_json::{Value, json};

const DIRECTORY: &str =
    r#"{"a":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","b":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#;
const AUTH: &str = "Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
fn start() -> Result<Host, Error> {
    let mut h = Host::open(DIRECTORY, "{}")?;
    let mut s = h.connect(AUTH)?;
    s.schedule("s", "job", "Recall locale", 1)?;
    s.next("s", 1)?;
    Ok(h)
}
fn batch(calls: &[(&str, Value)]) -> Command {
    let calls=calls.iter().enumerate().map(|(i,(name,args))|json!({"id":i.to_string(),"type":"function","function":{"name":name,"arguments":args.to_string()}})).collect::<Vec<_>>();
    Command::Model {
        response: json!({"choices":[{"message":{"tool_calls":calls}}]}),
    }
}
fn write() -> (&'static str, Value) {
    ("memory_put", json!({"key":"locale","value":"French"}))
}

#[test]
fn legacy_edits_and_tombstones_survive_reload() -> Result<(), Error> {
    let mut h = Host::open(
        DIRECTORY,
        r#"{"a":{"turns":[],"memory":{"locale":"English"}}}"#,
    )?;
    let mut s = h.connect(AUTH)?;
    let old = s.inspect("locale").unwrap();
    assert_eq!((old.revision, old.source), (0, &MemorySource::Unknown));
    s.correct("locale", 0, "Korean")?;
    assert_eq!(s.inspect("locale").unwrap().source, &MemorySource::User);
    assert!(s.search("English", 10).is_empty());
    assert_eq!(s.forget("locale", 0), Err(Error::Conflict));
    s.remember("a", "Korean")?;
    assert_eq!(s.search("Kore", 1)[0].key, "a");
    s.forget("locale", 1)?;
    assert!(s.search("locale", 10).is_empty());
    let mut h = Host::open(DIRECTORY, &h.snapshot().unwrap())?;
    assert!(
        h.connect("Bearer bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")?
            .search("Korean", 10)
            .is_empty()
    );
    let mut s = h.connect(AUTH)?;
    s.remember("locale", "Spanish")?;
    assert_eq!(s.correct("locale", 1, "French"), Err(Error::Conflict));
    assert_eq!(s.inspect("locale").unwrap().revision, 3);
    Ok(())
}

#[test]
fn queued_write_cannot_supersede_correction() -> Result<(), Error> {
    let mut h = start()?;
    let mut s = h.connect(AUTH)?;
    s.remember("locale", "English")?;
    s.apply(
        "s",
        "job",
        0,
        batch(&[("memory_get", json!({"key":"locale"})), write()]),
    )?;
    s.correct("locale", 1, "Korean")?;
    s.storage_step("s", "job", 1)?;
    assert_eq!(
        s.apply("s", "job", 2, Command::Approve),
        Err(Error::Conflict)
    );
    s.apply("s", "job", 2, Command::Reject)?;
    assert_eq!(s.recall("locale"), Some("Korean"));
    Ok(())
}

#[test]
fn retry_preserves_original_revision_across_restart() -> Result<(), Error> {
    for edited in [false, true] {
        let mut h = start()?;
        let mut s = h.connect(AUTH)?;
        s.apply("s", "job", 0, batch(&[write()]))?;
        s.apply("s", "job", 1, Command::Approve)?;
        s.apply(
            "s",
            "job",
            2,
            Command::Fail {
                error: "busy".into(),
            },
        )?;
        if edited {
            s.remember("locale", "Korean")?;
        }
        let mut h = Host::open(DIRECTORY, &h.snapshot().unwrap())?;
        let mut s = h.connect(AUTH)?;
        s.apply("s", "job", 3, Command::Retry)?;
        if edited {
            assert_eq!(s.storage_step("s", "job", 4), Err(Error::Conflict));
            assert_eq!(s.recall("locale"), Some("Korean"));
        } else {
            s.storage_step("s", "job", 4)?;
            let hit = s.inspect("locale").unwrap();
            assert_eq!((hit.value, hit.revision), ("French", 1));
            assert_eq!(
                hit.source,
                &MemorySource::Operation {
                    session: "s".into(),
                    operation: "job".into()
                }
            );
        }
    }
    Ok(())
}

#[test]
fn search_tool_returns_bounded_json() -> Result<(), Error> {
    let mut h = start()?;
    let mut s = h.connect(AUTH)?;
    s.remember("locale", &"한\0".repeat(4096))?;
    s.apply(
        "s",
        "job",
        0,
        batch(&[("memory_search", json!({"query":"locale"}))]),
    )?;
    s.storage_step("s", "job", 1)?;
    let Some(Effect::Model { body }) = s.get("s", "job")?.run.effect() else {
        panic!()
    };
    let output = body["messages"][3]["content"].as_str().unwrap();
    assert!(output.len() <= 8192);
    let hits: Value = serde_json::from_str(output).unwrap();
    assert_eq!(hits[0]["key"], "locale");
    assert_eq!(hits[0]["truncated"], true);
    assert!(hits[0]["value"].as_str().unwrap().starts_with("한\0"));
    Ok(())
}

#[test]
fn approved_write_without_legacy_guard_fails_closed() -> Result<(), Error> {
    let mut h = start()?;
    let mut s = h.connect(AUTH)?;
    s.apply("s", "job", 0, batch(&[write()]))?;
    s.apply("s", "job", 1, Command::Approve)?;
    let mut snapshot: Value = serde_json::from_str(&h.snapshot().unwrap()).unwrap();
    snapshot["a"]["turns"][0]
        .as_object_mut()
        .unwrap()
        .remove("expected");
    let mut restored = Host::open(DIRECTORY, &snapshot.to_string())?;
    let mut s = restored.connect(AUTH)?;
    assert_eq!(s.storage_step("s", "job", 2), Err(Error::Conflict));
    assert_eq!(s.recall("locale"), None);
    s.apply("s", "job", 2, Command::Cancel)
}

#[test]
fn delayed_model_cannot_restore_a_forgotten_read() -> Result<(), Error> {
    for read in [
        ("memory_get", json!({"key":"locale"})),
        ("memory_search", json!({"query":"French"})),
    ] {
        let mut h = start()?;
        let mut s = h.connect(AUTH)?;
        s.remember("locale", "French")?;
        s.apply("s", "job", 0, batch(&[read]))?;
        s.storage_step("s", "job", 1)?;
        s.forget("locale", 1)?;
        let mut h = Host::open(DIRECTORY, &h.snapshot().unwrap())?;
        let mut s = h.connect(AUTH)?;
        s.apply("s", "job", 2, batch(&[write()]))?;
        assert_eq!(
            s.apply("s", "job", 3, Command::Approve),
            Err(Error::Conflict)
        );
        assert!(s.recall("locale").is_none());
    }
    Ok(())
}
