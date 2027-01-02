use intelligence::{Access, Batch, Error, Host, Scope, Sources, Teams};
const DIRECTORY: &str =
    r#"{"a":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","b":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#;
const A: &str = "Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "Bearer bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[test]
fn reminders_do_not_run_documents_or_share_access() -> Result<(), Error> {
    let mut host = Host::open(DIRECTORY, "{}")?;
    let mut teams = Teams::open("{}")?;
    let mut sources = Sources::open("{}")?;
    teams.set_access("work", "a", Some(Access::Editor))?;
    for (id, scope) in [("personal", Scope::Personal), ("work", Scope::Team("work"))] {
        sources.set_access(id, "a", Some(Access::Editor))?;
        host.brain(A, &mut teams)?.refresh(
            &mut sources,
            scope,
            id,
            1,
            Batch::documents(&[("plan.md", "private body")])?,
        )?;
    }
    let mut a = host.connect(A)?;
    assert_eq!(
        a.remind(&sources, "r", "work", "plan.md", 1, 10),
        Err(Error::Missing)
    );
    assert_eq!(
        a.remind(&sources, "r", "personal", "plan.md", 2, 10),
        Err(Error::Conflict)
    );
    a.remind(&sources, "r", "personal", "plan.md", 1, 10)?;
    assert!(a.due_reminders(&sources, 9).is_empty());
    assert_eq!(a.pending().count(), 0);
    let saved = host.snapshot().unwrap();
    assert!(!saved.contains("private body"));
    let mut host = Host::open(DIRECTORY, &saved)?;
    assert!(host.connect(B)?.due_reminders(&sources, 10).is_empty());
    let mut a = host.connect(A)?;
    assert_eq!(a.due_reminders(&sources, 10)[0].item.text, "private body");
    sources.set_access("personal", "a", None)?;
    assert!(a.due_reminders(&sources, 11).is_empty());
    assert!(a.dismiss_reminder("r"));
    assert!(!a.dismiss_reminder("r"));
    Ok(())
}
