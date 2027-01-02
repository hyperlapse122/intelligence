#![cfg(unix)]

use intelligence::{Access, EmbeddingIndex, Error, Hit, Host, Scope, Sources, Teams, WordVectors};
use std::{fs, process::Command};

#[test]
fn live_document_changes_reach_ranked_search() -> Result<(), Error> {
    let root = std::env::temp_dir().join(format!("intelligence-live-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let feed = root.join("feed.json");
    let note = root.join("today.md");
    let publish = || {
        let status = Command::new("python3")
            .args([
                "-B",
                "-c",
                r#"
import documents, sync, sys
from pathlib import Path
path = Path(sys.argv[1])
sync.refresh(dict(source="notes", owner="team:work", adapter="documents",
                  root=str(path.parent), interval=60, readers=["a"],acl_file=str(path.parent/"policy.json"),key_env="TEST_FEED_KEY"), path, documents)
"#,
            ])
            .env("TEST_FEED_KEY","ab".repeat(32))
            .arg(&feed)
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/orbit"))
            .status()
            .unwrap();
        assert!(status.success());
    };
    let policy = root.join("policy.json");
    fs::write(&policy, r#"{"today.md":["a"]}"#).unwrap();
    fs::write(&note, "기차").unwrap();
    publish();
    let original = fs::read(&feed).unwrap();
    assert!(original.starts_with(b"IBF1"));
    assert!(
        !original
            .windows("기차".len())
            .any(|part| part == "기차".as_bytes())
    );
    let host = Host::open(r#"{"a":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#, "{}")?;
    let mut teams = Teams::open("{}")?;
    teams.set_access("work", "a", Some(Access::Reader))?;
    let brain = host.brain("Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", &mut teams)?;
    let mut sources = Sources::open("{}")?;
    sources.set_access("notes", "a", Some(Access::Reader))?;
    let scopes = [Scope::Team("work")];
    let model = WordVectors::load("3 2\n기차 1 0\n열차 1 0\n정원 0 1\n".as_bytes())?;
    assert_eq!(
        sources.load_live("notes", "person:a", &feed, &[0xab; 32]),
        Err(Error::Unauthorized)
    );
    sources.load_live("notes", "team:work", &feed, &[0xab; 32])?;
    let mut index = EmbeddingIndex::new(10);
    let result =
        brain.retrieve_indexed(&sources, &scopes, "열차", 1, ("test", &model), &mut index)?;
    assert!(
        matches!(result[0].hit,Hit::Imported{item,generation:1,..} if item.citation=="today.md")
    );
    assert_eq!(sources.snapshot().unwrap(), "{}");
    fs::write(&policy, "{}").unwrap();
    publish();
    sources.load_live("notes", "team:work", &feed, &[0xab; 32])?;
    assert!(
        brain
            .retrieve_indexed(&sources, &scopes, "열차", 1, ("test", &model), &mut index)?
            .is_empty()
    );
    assert!(
        brain
            .search_with_sources(&sources, &scopes, "기차", 1)?
            .is_empty()
    );
    fs::write(&policy, r#"{"today.md":["a"]}"#).unwrap();
    fs::write(&note, "정원").unwrap();
    publish();
    sources.load_live("notes", "team:work", &feed, &[0xab; 32])?;
    assert!(
        brain
            .retrieve(&sources, &scopes, "열차", 1, Some(&model))?
            .is_empty()
    );
    assert_eq!(brain.retrieve(&sources, &scopes, "정원", 1, None)?.len(), 1);
    let clean = fs::read(&feed).unwrap();
    let mut changed = clean.clone();
    *changed.last_mut().unwrap() ^= 1;
    fs::write(&feed, changed).unwrap();
    assert_eq!(
        sources.load_live("notes", "team:work", &feed, &[0xab; 32]),
        Err(Error::Unauthorized)
    );
    assert!(
        brain
            .search_with_sources(&sources, &scopes, "정원", 1)?
            .is_empty()
    );
    fs::write(&feed, clean).unwrap();
    fs::remove_file(&note).unwrap();
    publish();
    sources.load_live("notes", "team:work", &feed, &[0xab; 32])?;
    assert!(
        brain
            .search_with_sources(&sources, &scopes, "", 1)?
            .is_empty()
    );
    fs::write(&feed, original).unwrap();
    assert_eq!(
        sources.load_live("notes", "team:work", &feed, &[0xab; 32]),
        Err(Error::Conflict)
    );
    assert!(
        brain
            .search_with_sources(&sources, &scopes, "", 1)?
            .is_empty()
    );
    Ok(())
}

#[test]
fn live_personal_feed_requires_owner_and_unexpired_lease() -> Result<(), Error> {
    let path = std::env::temp_dir().join(format!("personal-feed-{}.json", std::process::id()));
    let mut feed = serde_json::json!({
        "source":"inbox","owner":"person:a","identity":"mailbox","generation":1,
        "expires":u64::MAX,"readers":{"7":["a","b"]},
        "items":{"7":{"id":"7","title":"Travel","text":"train","citation":"icloud:mail:7"}}
    });
    let host = Host::open(
        r#"{"a":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","b":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#,
        "{}",
    )?;
    let mut teams = Teams::open("{}")?;
    let mut sources = Sources::open("{}")?;
    for person in ["a", "b"] {
        sources.set_access("inbox", person, Some(Access::Reader))?;
    }
    let write = |data: &serde_json::Value| {
        use ring::{
            aead::*,
            rand::{SecureRandom, SystemRandom},
        };
        let mut raw = data.to_string().into_bytes();
        let mut nonce = [0u8; 12];
        SystemRandom::new().fill(&mut nonce).unwrap();
        let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &[0xab; 32]).unwrap());
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(b"IBF1feed:v1"),
            &mut raw,
        )
        .unwrap();
        fs::write(&path, [&b"IBF1"[..], &nonce, &raw].concat()).unwrap();
    };
    write(&feed);
    sources.load_live("inbox", "person:a", &path, &[0xab; 32])?;
    let query =
        |authorization: &str, sources: &Sources, teams: &mut Teams| -> Result<usize, Error> {
            Ok(host
                .brain(authorization, teams)?
                .retrieve(sources, &[Scope::Personal], "travel", 10, None)?
                .len())
        };
    let ada = "Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    assert_eq!(query(ada, &sources, &mut teams)?, 1);
    assert_eq!(
        query(
            "Bearer bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            &sources,
            &mut teams
        )?,
        0
    );
    feed["expires"] = 0.into();
    write(&feed);
    assert_eq!(
        sources.load_live("inbox", "person:a", &path, &[0xab; 32]),
        Err(Error::Missing)
    );
    fs::remove_file(path).unwrap();
    assert_eq!(query(ada, &sources, &mut teams)?, 0);
    Ok(())
}

#[test]
fn briefing_merges_personal_calendar_and_reminder_until_access_is_removed() -> Result<(), Error> {
    use intelligence::life::Origin;
    let root = std::env::temp_dir().join(format!("calendar-feed-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let mut sources = Sources::open("{}")?;
    let publish = |sources: &mut Sources,
                   source: &str,
                   owner: &str,
                   reader: &str|
     -> Result<(), Error> {
        let feed = root.join(source);
        let status = Command::new("python3")
                .args([
                    "-B",
                    "-c",
                    r#"
import drive, sync, sys
from pathlib import Path
from unittest.mock import patch
path, source, owner, reader=sys.argv[1:]
event={"id":"e","summary":"Trip","htmlLink":"https://calendar.google.com/a",
       "start":{"dateTime":"2026-03-01T10:00:00Z"},"end":{"dateTime":"2026-03-01T11:00:00Z"}}
with patch.object(sync, "authorized_client", return_value=lambda url: {"items":[event],"nextSyncToken":"done"}):
    sync.refresh(dict(source=source,owner=owner,adapter="drive",service="calendar",
        account="me",interval=60,readers=[reader],key_env="TEST_FEED_KEY"),Path(path),drive)
"#,
                ])
                .arg(&feed)
                .args([source, owner, reader])
                .env("TEST_FEED_KEY", "ab".repeat(32))
                .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/orbit"))
                .status()
                .unwrap();
        assert!(status.success());
        sources.load_live(source, owner, &feed, &[0xab; 32])
    };
    for (source, owner) in [("work", "team:work"), ("home", "person:a")] {
        sources.set_access(source, "a", Some(Access::Reader))?;
        publish(&mut sources, source, owner, "a")?;
    }
    let mut host = Host::open(r#"{"a":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#, "{}")?;
    let mut s = host.connect("Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")?;
    let start = 1772359200;
    s.remind(&sources, "pack", "home", "e", 1, start - 60)?;
    let day = s.daily_briefing(&sources, start - 120, "Asia/Seoul")?;
    assert_eq!(day.agenda.len(), 2);
    assert!(matches!(
        day.agenda[0].origin,
        Origin::Reminder { id: "pack", .. }
    ));
    assert_eq!(
        day.agenda[1].origin,
        Origin::Calendar {
            source: "home",
            item: "e"
        }
    );
    assert_eq!(day.agenda[1].end, Some(start + 3600));
    publish(&mut sources, "home", "person:a", "b")?;
    fs::remove_dir_all(root).unwrap();
    let day = s.daily_briefing(&sources, start, "Asia/Seoul")?;
    assert!(day.agenda.is_empty() && day.overdue.is_empty());
    Ok(())
}
