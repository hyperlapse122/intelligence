use intelligence::life::{Change, Origin, Repeat};
use intelligence::{Error, Host, Sources};

const DIRECTORY: &str =
    r#"{"a":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","b":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#;
const A: &str = "Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "Bearer bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn create(title: &str, end: Option<u64>) -> Change {
    Change::Create {
        title: title.into(),
        start: 100,
        end,
        repeat: Repeat::Once,
        zone: "UTC".into(),
    }
}

#[test]
fn only_the_reviewed_change_can_be_applied_in_its_personal_space() -> Result<(), Error> {
    let mut host = Host::open(DIRECTORY, r#"{"a":{"turns":[],"memory":{}}}"#)?;
    let sources = Sources::open("{}")?;
    let change = create("Pay bill", None);
    let replacement = create("Different task", None);

    let mut a = host.connect(A)?;
    a.propose_life("bill", change.clone())?;
    assert_eq!(a.pending_life().collect::<Vec<_>>(), [("bill", &change)]);
    assert!(a.daily_briefing(&sources, 0, "UTC")?.agenda.is_empty());
    assert_eq!(
        a.propose_life("bill", replacement.clone()),
        Err(Error::Conflict)
    );
    assert_eq!(
        a.approve_life("bill", &replacement, 1),
        Err(Error::Conflict)
    );

    let mut host = Host::open(DIRECTORY, &host.snapshot().unwrap())?;
    let mut b = host.connect(B)?;
    assert_eq!(b.pending_life().count(), 0);
    assert_eq!(b.approve_life("bill", &change, 1), Err(Error::Missing));
    b.propose_life("bill", replacement.clone())?;
    b.approve_life("bill", &replacement, 1)?;

    let mut a = host.connect(A)?;
    assert_eq!(a.pending_life().collect::<Vec<_>>(), [("bill", &change)]);
    a.approve_life("bill", &change, 1)?;
    let mut host = Host::open(DIRECTORY, &host.snapshot().unwrap())?;
    let mut a = host.connect(A)?;
    a.propose_life("bill", change.clone())?;
    a.approve_life("bill", &change, 2)?;
    assert_eq!(a.reject_life("bill"), Err(Error::Conflict));
    assert_eq!(a.pending_life().count(), 0);
    let report = a.daily_briefing(&sources, 0, "UTC")?;
    assert_eq!(report.agenda.len(), 1);
    assert_eq!(report.agenda[0].title, "Pay bill");
    assert_eq!(
        report.agenda[0].origin,
        Origin::Local {
            series: "bill",
            index: 0,
        }
    );
    Ok(())
}

#[test]
fn approval_rechecks_the_occurrence_and_preserves_the_original_completion_time() -> Result<(), Error>
{
    let mut host = Host::open(DIRECTORY, "{}")?;
    let sources = Sources::open("{}")?;
    let mut a = host.connect(A)?;
    let task = create("Take out the bins", None);
    a.propose_life("bins", task.clone())?;
    a.approve_life("bins", &task, 1)?;
    let cancel = Change::Cancel {
        series: "bins".into(),
        index: 0,
    };
    let complete = Change::Complete {
        series: "bins".into(),
        index: 0,
    };
    a.propose_life("cancel-bins", cancel.clone())?;
    a.propose_life("complete-bins", complete.clone())?;
    a.approve_life("complete-bins", &complete, 120)?;
    assert_eq!(
        a.approve_life("cancel-bins", &cancel, 121),
        Err(Error::Conflict)
    );
    assert_eq!(
        a.pending_life().collect::<Vec<_>>(),
        [("cancel-bins", &cancel)]
    );

    let mut host = Host::open(DIRECTORY, &host.snapshot().unwrap())?;
    let mut a = host.connect(A)?;
    a.approve_life("complete-bins", &complete, 121)?;
    let report = a.daily_briefing(&sources, 200, "UTC")?;
    assert!(report.overdue.is_empty());
    assert_eq!(report.completed.len(), 1);
    assert_eq!(report.completed[0].0, 120);
    assert_eq!(report.completed[0].1.title, "Take out the bins");
    Ok(())
}

#[test]
fn rejected_changes_stay_rejected_and_events_cannot_be_completed() -> Result<(), Error> {
    let mut host = Host::open(DIRECTORY, "{}")?;
    let sources = Sources::open("{}")?;
    let mut a = host.connect(A)?;
    let event = create("Appointment", Some(200));
    a.propose_life("declined", event.clone())?;
    a.reject_life("declined")?;

    let mut host = Host::open(DIRECTORY, &host.snapshot().unwrap())?;
    let mut a = host.connect(A)?;
    a.propose_life("declined", event.clone())?;
    a.reject_life("declined")?;
    assert_eq!(a.pending_life().count(), 0);
    assert_eq!(a.approve_life("declined", &event, 1), Err(Error::Conflict));
    assert!(a.daily_briefing(&sources, 0, "UTC")?.agenda.is_empty());

    a.propose_life("appointment", event.clone())?;
    a.approve_life("appointment", &event, 1)?;
    assert_eq!(
        a.propose_life(
            "complete-appointment",
            Change::Complete {
                series: "appointment".into(),
                index: 0,
            },
        ),
        Err(Error::Invalid)
    );
    assert_eq!(a.pending_life().count(), 0);
    assert_eq!(a.daily_briefing(&sources, 0, "UTC")?.agenda.len(), 1);
    Ok(())
}
