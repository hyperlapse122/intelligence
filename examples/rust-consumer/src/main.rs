use intelligence::{Command, Effect, Error, Host, Status};
use serde_json::json;

fn main() -> Result<(), Error> {
    let alice = "a".repeat(32);
    let bob = "b".repeat(32);
    let directory = json!({"user_1":alice,"user_2":bob}).to_string();
    let mut host = Host::open(&directory, "{}")?;
    let mut a = host.connect(&format!("Bearer {alice}"))?;
    a.remember("key", "alice-only")?;
    a.schedule("chat", "one", "private question", 10)?;
    assert!(a.next("chat", 9)?.is_none());
    let version = a.next("chat", 10)?.unwrap().version;
    let mut b = host.connect(&format!("Bearer {bob}"))?;
    assert!(b.recall("key").is_none());
    assert_eq!(
        b.apply("chat", "one", version, Command::Cancel),
        Err(Error::Missing)
    );
    b.schedule("chat", "one", "another question", 10)?;
    b.next("chat", 10)?;
    b.apply("chat", "one", 0, Command::Cancel)?;
    let saved = host.snapshot().unwrap();
    assert!(!saved.contains(&alice));
    let mut restored = Host::open(&directory, &saved)?;
    let mut a = restored.connect(&format!("Bearer {alice}"))?;
    assert_eq!(a.recall("key"), Some("alice-only"));
    assert!(matches!(a.get("chat", "one")?.run.status, Status::Ready));
    a.apply("chat","one",version,Command::Model{response:json!({"choices":[{"message":{"content":"answer"}}],"usage":{"total_tokens":5}})})?;
    assert_eq!(
        a.apply("chat", "one", version, Command::Cancel),
        Err(Error::Conflict)
    );
    a.schedule("chat", "two", "follow-up", 11)?;
    let Some(Effect::Model { body }) = a.next("chat", 11)?.unwrap().run.effect() else {
        panic!("missing follow-up")
    };
    assert!(body.to_string().contains("private question"));
    assert!(!body.to_string().contains("another question"));
    println!("Space isolation, recovery and follow-up passed");
    Ok(())
}
