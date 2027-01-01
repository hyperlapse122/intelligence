use anyhow::Result;
use intelligence_tools::monitor::Monitor;
use jiff::{Timestamp, ToSpan};
use sqlx::{SqlitePool, sqlite::SqlitePoolOptions};
use std::fs;
fn at(s: &str) -> Timestamp {
    format!("2026-{s}:00Z").parse().unwrap()
}
async fn memory() -> Result<Monitor> {
    Monitor::new(
        SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?,
    )
    .await
}

#[tokio::test]
async fn dst_gap_and_fold() -> Result<()> {
    let m = memory().await?;
    m.add_reminder(
        "gap",
        "Gap",
        "02:30",
        "America/New_York",
        at("03-08T00:00"),
        None,
        false,
    )
    .await?;
    m.tick(at("03-08T06:59"), None).await?;
    assert!(m.history(0, 100).await?.is_empty());
    m.tick(at("03-08T07:00"), None).await?;
    m.tick(at("03-09T06:30"), None).await?;
    assert_eq!(
        m.history(0, 100)
            .await?
            .iter()
            .map(|e| e.at)
            .collect::<Vec<_>>(),
        [at("03-08T07:00"), at("03-09T06:30")]
    );
    m.add_reminder(
        "fold",
        "Fold",
        "01:30",
        "America/New_York",
        at("11-01T04:00"),
        None,
        true,
    )
    .await?;
    for t in ["11-01T05:29", "11-01T05:30", "11-01T06:30", "11-02T12:00"] {
        m.tick(at(t), None).await?;
    }
    assert_eq!(
        m.history(0, 1000)
            .await?
            .iter()
            .filter(|e| e.name == "fold")
            .map(|e| e.at)
            .collect::<Vec<_>>(),
        [at("11-01T05:30")]
    );
    Ok(())
}
#[tokio::test]
async fn quiet_and_ack() -> Result<()> {
    let m = memory().await?;
    let due = at("01-01T22:00");
    for _ in 0..2 {
        m.add_reminder(
            "quiet",
            "Quiet",
            "22:00",
            "UTC",
            due,
            Some(("21:00", "07:00")),
            false,
        )
        .await?;
        m.tick(due, None).await?;
    }
    assert!(m.pending(due, 100).await?.is_empty());
    assert_eq!(m.history(0, 100).await?.len(), 1);
    let now = at("01-02T07:00");
    let id = m.pending(now, 100).await?[0].id;
    for _ in 0..2 {
        m.acknowledge(id, now).await?;
    }
    assert!(m.pending(now, 100).await?.is_empty());
    assert!(m.history(0, 100).await?[0].acknowledged);
    Ok(())
}
#[tokio::test]
async fn outage_and_stale() -> Result<()> {
    let m = memory().await?;
    m.add_watch("snapshot", None, "UTC", None).await?;
    let now = at("01-01T00:00");
    for (i, v) in [
        Some("a"),
        Some("a"),
        None,
        None,
        Some("a"),
        Some("b"),
        Some("a"),
    ]
    .into_iter()
    .enumerate()
    {
        m.observe("snapshot", v.map(str::as_bytes), now + (i as i64).seconds())
            .await?;
    }
    m.observe("snapshot", Some(b"stale"), now).await?;
    let events = m.history(0, 100).await?;
    assert_eq!(
        events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(),
        ["baseline", "outage", "recovery", "change", "change"]
    );
    assert_eq!(m.pending(now + 7.seconds(), 100).await?, events[1..]);
    Ok(())
}
#[tokio::test]
async fn restart_and_report() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("input");
    let url = format!("sqlite://{}?mode=rwc", dir.path().join("db").display());
    let now = at("01-01T00:00");
    fs::write(&file, "first")?;
    let db = SqlitePool::connect(&url).await?;
    let m = Monitor::new(db.clone()).await?;
    m.add_watch("file", file.to_str(), "UTC", Some(("22:00", "00:00")))
        .await?;
    m.tick(now, None).await?;
    db.close().await;
    fs::write(&file, "second")?;
    let db = SqlitePool::connect(&url).await?;
    let m = Monitor::new(db.clone()).await?;
    m.tick(now, None).await?;
    let id = m.pending(now, 100).await?[0].id;
    let report = m.report(id, now, |a, b| (a, b)).await?;
    assert!(report.1.contains("change") && !report.1.contains("second"));
    assert!(m.report(id, at("01-01T22:30"), |_, _| ()).await.is_err());
    db.close().await;
    let m = Monitor::new(SqlitePool::connect(&url).await?).await?;
    assert_eq!(report, m.report(id, now, |a, b| (a, b)).await?);
    Ok(())
}
#[tokio::test]
async fn grants_require_current_authority_and_file_identity() -> Result<()> {
    let m = memory().await?;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("input");
    fs::write(&file, "first")?;
    let now = at("01-01T00:00");
    m.approve_file("f", file.to_str().unwrap(), "rev", 60, now + 10.minutes())
        .await?;
    m.tick(now, None).await?;
    assert!(m.history(0, 100).await?.is_empty());
    let check = |n: &str, p: &str, r: &str| n == "f" && Path::new(p) == file && r == "rev";
    use std::path::Path;
    m.tick(now, Some(&check)).await?;
    fs::rename(&file, dir.path().join("old"))?;
    fs::write(&file, "other")?;
    m.tick(now + 59.seconds(), Some(&check)).await?;
    assert_eq!(m.history(0, 100).await?.len(), 1);
    m.tick(now + 60.seconds(), Some(&check)).await?;
    assert_eq!(m.history(0, 100).await?[1].kind, "outage");
    m.revoke_file("f", "rev").await?;
    fs::rename(dir.path().join("old"), file.as_path())?;
    m.tick(now + 120.seconds(), Some(&check)).await?;
    assert_eq!(m.history(0, 100).await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn concurrent_ticks_emit_a_one_shot_reminder_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let url = format!("sqlite://{}?mode=rwc", dir.path().join("db").display());
    let db = SqlitePool::connect(&url).await?;
    let first = Monitor::new(db.clone()).await?;
    let second = Monitor::new(db).await?;
    let now = at("01-01T08:00");
    first
        .add_reminder("once", "Check", "08:00", "UTC", now, None, true)
        .await?;

    tokio::try_join!(first.tick(now, None), second.tick(now, None))?;
    let events = first.pending(now, 100).await?;
    assert_eq!(events.len(), 1);
    assert_eq!((&*events[0].name, &*events[0].detail), ("once", "Check"));
    Ok(())
}
