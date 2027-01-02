use intelligence::{
    Error, Host, Sources,
    life::{Change, Origin, Repeat},
};
const A: &str = "Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const DIR: &str = r#"{"a":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;
const NY: &str = "America/New_York";

fn unix(s: &str) -> u64 {
    s.parse::<jiff::Timestamp>().unwrap().as_second() as u64
}

fn create(start: u64, end: Option<u64>, repeat: Repeat) -> Change {
    Change::Create {
        title: "check in".into(),
        start,
        end,
        repeat,
        zone: NY.into(),
    }
}

#[test]
fn daily_series_uses_wall_time_and_weekly_review_tracks_actual_completion() -> Result<(), Error> {
    let mut host = Host::open(DIR, "{}")?;
    let sources = Sources::open("{}")?;
    let mut s = host.connect(A)?;
    let saturday = unix("2026-03-07T09:00:00-05:00");
    let sunday = unix("2026-03-08T09:00:00-04:00");
    let change = create(saturday, None, Repeat::Daily(3));
    s.propose_life("call", change.clone())?;
    let pending = s.daily_briefing(&sources, saturday, NY)?;
    assert_eq!(pending.pending_approvals, 1);
    assert!(pending.agenda.is_empty());
    s.approve_life("call", &change, saturday)?;
    let day = s.daily_briefing(&sources, sunday, NY)?;
    assert_eq!(day.end - day.start, 23 * 3600);
    assert_eq!(day.agenda.len(), 1);
    assert_eq!(day.agenda[0].start, sunday);
    assert_eq!(day.overdue[0].start, saturday);
    let done = Change::Complete {
        series: "call".into(),
        index: 0,
    };
    s.propose_life("done", done.clone())?;
    s.approve_life("done", &done, sunday)?;
    let review = s.weekly_review(&sources, sunday, NY)?;
    assert_eq!(review.end, unix("2026-03-09T00:00:00-04:00"));
    assert_eq!(review.completed[0].0, sunday);
    assert!(review.overdue.is_empty());
    assert_eq!(review.agenda.len(), 1);
    assert_eq!(
        review.agenda[0].origin,
        Origin::Local {
            series: "call",
            index: 1
        }
    );
    let monday = s.weekly_review(&sources, review.end, NY)?;
    assert!(monday.completed.is_empty());
    assert_eq!(monday.overdue.len(), 1);
    assert_eq!(
        monday.agenda[0].origin,
        Origin::Local {
            series: "call",
            index: 2
        }
    );
    Ok(())
}

#[test]
fn weekly_events_overlap_midnight_and_observe_fall_back() -> Result<(), Error> {
    let mut host = Host::open(DIR, "{}")?;
    let sources = Sources::open("{}")?;
    let mut s = host.connect(A)?;
    let first = unix("2026-10-25T23:30:00-04:00");
    let second = unix("2026-11-01T23:30:00-05:00");
    let change = create(first, Some(first + 3600), Repeat::Weekly(2));
    s.propose_life("trip", change.clone())?;
    s.approve_life("trip", &change, first)?;
    let report = s.daily_briefing(&sources, second, NY)?;
    assert_eq!(report.end - report.start, 25 * 3600);
    assert_eq!(report.agenda[0].start, second);
    let tomorrow = s.daily_briefing(&sources, report.end, NY)?;
    assert_eq!(tomorrow.agenda[0].end, Some(second + 3600));
    let cancel = Change::Cancel {
        series: "trip".into(),
        index: 1,
    };
    s.propose_life("cancel", cancel.clone())?;
    s.approve_life("cancel", &cancel, second)?;
    assert!(s.daily_briefing(&sources, second, NY)?.agenda.is_empty());
    assert_eq!(s.daily_briefing(&sources, first, NY)?.agenda.len(), 1);
    for invalid in [
        create(first, None, Repeat::Daily(0)),
        create(first, Some(first), Repeat::Once),
    ] {
        assert_eq!(s.propose_life("invalid", invalid), Err(Error::Invalid));
    }
    assert!(matches!(
        s.daily_briefing(&sources, first, "Invalid/Zone"),
        Err(Error::Invalid)
    ));
    Ok(())
}

#[test]
fn last_representable_task_is_visible_in_both_reports() -> Result<(), Error> {
    let mut host = Host::open(DIR, "{}")?;
    let sources = Sources::open("{}")?;
    let mut s = host.connect(A)?;
    let last = jiff::Timestamp::MAX.as_second() as u64;
    let change = create(last, None, Repeat::Once);
    s.propose_life("last", change.clone())?;
    s.approve_life("last", &change, last)?;
    for report in [
        s.daily_briefing(&sources, last, "UTC")?,
        s.weekly_review(&sources, last, "UTC")?,
    ] {
        assert_eq!(report.agenda[0].start, last);
        assert_eq!(report.end, last + 1);
    }
    Ok(())
}

#[test]
fn long_and_forever_series_are_lazy_and_report_truncation() -> Result<(), Error> {
    let mut host = Host::open(DIR, "{}")?;
    let sources = Sources::open("{}")?;
    let mut s = host.connect(A)?;
    let start = unix("1970-01-01T09:00:00-05:00");
    let now = unix("2026-03-08T09:00:00-04:00");
    for (id, repeat) in [
        ("long", Repeat::DailyCount(50_000)),
        ("forever", Repeat::WeeklyForever),
    ] {
        let change = create(start, None, repeat);
        s.propose_life(id, change.clone())?;
        s.approve_life(id, &change, start)?;
    }
    let done = Change::Complete {
        series: "long".into(),
        index: 40_000,
    };
    s.propose_life("done-long", done.clone())?;
    s.approve_life("done-long", &done, now)?;
    let report = s.daily_briefing(&sources, now, NY)?;
    assert!(report.truncated);
    let agenda = s.weekly_agenda(&sources, now, NY)?;
    assert!(!agenda.truncated);
    assert_eq!(agenda.completed.len(), 1);
    assert_eq!(agenda.agenda.len() + agenda.overdue.len(), 8);
    assert!(agenda.overdue.iter().all(|item| item.start >= agenda.start));
    assert_eq!(report.completed.len(), 1);
    assert_eq!(
        report.completed[0].1.origin,
        Origin::Local {
            series: "long",
            index: 40_000
        }
    );
    Ok(())
}
