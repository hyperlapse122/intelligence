use anyhow::Result;
use intelligence_integrations::{
    plugins::*,
    policy::{Policy, Review},
    programs::Programs,
};
use serde_json::{Value, json};
use sqlx::SqlitePool;
use std::cell::RefCell;

#[test]
fn reviewed_plugin_rejects_changed_inputs_source_and_invalid_results() -> Result<()> {
    let manifest =
        br#"{"version":1,"name":"scale","input":{"n":"integer"},"output":{"value":"integer"}}"#;
    let source = b"function main(inputs){return {value:inputs.n*2}}";
    let inputs = json!({"n":3});
    let pin = digest(manifest, source);
    let review = prepare(manifest, source, &inputs, &pin)?;
    for invalid in [json!({"n":true}), json!({"n":4}), json!({"n":3,"extra":0})] {
        assert!(execute(&review, manifest, source, &invalid, &pin, |_| panic!()).is_err());
    }
    assert!(execute(&review, manifest, b"changed", &inputs, &pin, |_| panic!()).is_err());
    for malformed in [
        r#"{"version":1,"version":1,"name":"test","input":{},"output":{}}"#,
        r#"{"version":1,"name":"test","input":{},"output":{"k":"integer","k":"integer"}}"#,
        r#"{"version":1,"name":"test","input":{},"output":{},"network":true}"#,
    ] {
        let m = malformed.as_bytes();
        assert!(prepare(m, source, &json!({}), &digest(m, source)).is_err());
    }
    for raw in [
        r#"{"value":true}"#.into(),
        r#"{"value":1,"value":2}"#.into(),
        " ".repeat(8193) + r#"{"value":1}"#,
    ] {
        assert!(execute(&review, manifest, source, &inputs, &pin, |_| Ok(raw)).is_err());
    }
    assert_eq!(
        execute(&review, manifest, source, &inputs, &pin, |_| Ok(
            r#"{"value":6}"#.into()
        ))?,
        json!({"value":6})
    );
    Ok(())
}
#[tokio::test]
async fn claim_survives_reopen_and_rejects_stale_or_exhausted_steps() -> Result<()> {
    let db = SqlitePool::connect("sqlite::memory:").await?;
    let open = |image: &str| {
        Programs::new(
            db.clone(),
            "demo",
            json!({"image":image}),
            json!({"file_read":"Read document"}),
        )
    };
    let program = open("node").await?;
    program
        .start("task", "return {tool:search('Read')[0],args:{}}")
        .await?;
    assert!(
        open("changed")
            .await?
            .advance("task", |_, _, _| panic!())
            .await
            .is_err()
    );
    assert!(
        program
            .advance("task", |_, _, _| Ok(r#"{"tool":"other","args":{}}"#.into()))
            .await
            .is_err()
    );
    let run = |_: &Value, _: &str, _: &str| Ok(r#"{"tool":"file_read","args":{}}"#.into());
    for step in 0..8 {
        let review = program.advance("task", run).await?;
        assert_eq!(review["step"], step);
        assert!(program.record(&review, json!("text")).await.is_err());
        let mut altered = review.clone();
        altered["source"] = json!("other");
        assert!(program.claim(&altered).await.is_err());
        let claim = program.claim(&review).await?;
        let reopened = open("node").await?;
        assert_eq!(reopened.advance("task", |_, _, _| panic!()).await?, claim);
        assert!(reopened.claim(&review).await.is_err());
        assert!(reopened.claim(&claim).await.is_err());
        assert!(
            reopened
                .record(&claim, json!("x".repeat(8192)))
                .await
                .is_err()
        );
        reopened.record(&claim, json!("text")).await?;
        assert!(program.record(&claim, json!("text")).await.is_err());
    }
    assert!(program.advance("task", run).await.is_err());
    let done = program
        .advance("task", |_, _, _| Ok(r#"{"done":true}"#.into()))
        .await?;
    assert_eq!(done["proposal"], json!({"done":true}));
    assert!(program.claim(&done).await.is_err());
    Ok(())
}
#[tokio::test]
async fn approval_binds_live_rules_operator_config_run_and_pending_arguments() -> Result<()> {
    let rules = RefCell::new(
        json!({"tenant":"red","version":"v1","grants":{"sam":{"file_write":30},"pat":{"file_write":30}}}),
    );
    let policy = Policy::new("red", &[42; 32], || Ok(rules.borrow().clone()))?;
    let config = json!({"tenant":"red","file_paths":["plan"]});
    let call = json!({"name":"file_write","args":{"path":"plan","value":"data"}});
    let view = json!({"version":8,"run":{"status":"Approval","pending":[call]}});
    let r = Review {
        principal: "sam",
        endpoint: "https://example.invalid",
        run_id: "run",
        reviewed: &view,
        config: &config,
        credentials: &[],
    };
    let approval = policy.issue(&r).await?;
    assert_eq!(policy.verify(&approval, &r).await?, (config.clone(), call));
    let mut changed = view.clone();
    changed["run"]["pending"][0]["args"]["value"] = json!("edited");
    let wrong = json!({"tenant":"blue"});
    assert!(
        policy
            .issue(&Review {
                config: &wrong,
                ..r
            })
            .await
            .is_err()
    );
    let changed_cfg = json!({"tenant":"red","file_paths":["other"]});
    for other in [
        Review {
            principal: "pat",
            ..r
        },
        Review {
            run_id: "other",
            ..r
        },
        Review {
            reviewed: &changed,
            ..r
        },
        Review {
            config: &changed_cfg,
            ..r
        },
        Review {
            endpoint: "https://other.invalid",
            ..r
        },
    ] {
        assert!(policy.verify(&approval, &other).await.is_err());
    }
    let mut altered = approval.clone();
    altered["expires"] = json!(0);
    assert!(policy.verify(&altered, &r).await.is_err());
    rules.borrow_mut()["version"] = json!("v2");
    assert!(policy.verify(&approval, &r).await.is_err());
    rules.borrow_mut()["grants"]["sam"] = json!({});
    assert!(policy.issue(&r).await.is_err());
    assert!(policy.verify(&approval, &r).await.is_err());
    Ok(())
}
#[tokio::test]
async fn file_grant_requires_live_consent_cadence_and_same_file() -> Result<()> {
    use intelligence_tools::monitor::Monitor;
    use std::{cell::Cell, fs};
    let db = SqlitePool::connect("sqlite::memory:").await?;
    let m = Monitor::new(db.clone()).await?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("source");
    fs::write(&path, "original")?;
    let at = |n: i64| jiff::Timestamp::from_second(1800000000 + n).unwrap();
    m.approve_file("watch", path.to_str().unwrap(), "rev1", 10, at(30))
        .await?;
    let count = Cell::new(0);
    let allow = |name: &str, file: &str, rev: &str| {
        assert_eq!((name, file, rev), ("watch", path.to_str().unwrap(), "rev1"));
        count.set(count.get() + 1);
        true
    };
    m.tick(at(0), None).await?;
    m.tick(at(0), Some(&|_, _, _| false)).await?;
    m.tick(at(30), Some(&allow)).await?;
    assert!(m.history(0, 100).await?.is_empty());
    m.tick(at(0), Some(&allow)).await?;
    assert_eq!(count.get(), 1);
    fs::rename(&path, path.with_extension("old"))?;
    fs::write(&path, "replacement")?;
    let m = Monitor::new(db).await?;
    m.tick(at(9), Some(&allow)).await?;
    assert_eq!(m.history(0, 100).await?.len(), 1);
    m.tick(at(10), Some(&allow)).await?;
    assert_eq!(m.history(0, 100).await?.last().unwrap().kind, "outage");
    m.revoke_file("watch", "rev1").await?;
    m.tick(at(20), Some(&allow)).await?;
    assert_eq!(count.get(), 2);
    Ok(())
}

#[tokio::test]
#[ignore = "requires a local Node runtime for the fixed guest fixtures"]
async fn node_guest_plugin_and_resume() -> Result<()> {
    // Only the two literal fixtures below may run outside the isolated backend.
    fn fixture(script: &str) -> Result<String> {
        let result = std::process::Command::new("node")
            .arg("-e")
            .arg(script)
            .output()?;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        Ok(String::from_utf8(result.stdout)?)
    }
    let manifest =
        br#"{"version":1,"name":"scale","input":{"n":"integer"},"output":{"value":"integer"}}"#;
    let source = b"function main(inputs){return {value:inputs.n*2}}";
    let inputs = json!({"n":3});
    let pin = digest(manifest, source);
    let review = prepare(manifest, source, &inputs, &pin)?;
    assert_eq!(
        execute(&review, manifest, source, &inputs, &pin, fixture)?,
        json!({"value":6})
    );
    let db = SqlitePool::connect("sqlite::memory:").await?;
    let open = || {
        Programs::new(
            db.clone(),
            "demo",
            json!({"image":"node"}),
            json!({"file_read":"Read document"}),
        )
    };
    let program = open().await?;
    program
        .start(
            "task",
            r#"if (!history.length) return {tool:search("Read")[0],args:{path:"a"}};
return {done:history[0].result.toUpperCase()};"#,
        )
        .await?;
    let review = program
        .advance("task", |_, script, _| fixture(script))
        .await?;
    assert_eq!(
        review["proposal"],
        json!({"tool":"file_read","args":{"path":"a"}})
    );
    let resumed = open().await?;
    resumed
        .record(&resumed.claim(&review).await?, json!("sample"))
        .await?;
    let done = resumed
        .advance("task", |_, script, _| fixture(script))
        .await?;
    assert_eq!(done["proposal"], json!({"done":"SAMPLE"}));
    Ok(())
}

#[tokio::test]
async fn equal_program_keys_have_independent_tenant_claims() -> Result<()> {
    let db = SqlitePool::connect("sqlite::memory:").await?;
    let red = Programs::new(db.clone(), "red", json!({}), json!({"read":"Read"})).await?;
    let blue = Programs::new(db, "blue", json!({}), json!({"read":"Read"})).await?;
    let run = |_: &Value, _: &str, _: &str| Ok(r#"{"tool":"read","args":{}}"#.into());
    for program in [&red, &blue] {
        program
            .start("task", "return {tool:'read',args:{}}")
            .await?;
    }
    let red_review = red.advance("task", run).await?;
    let blue_review = blue.advance("task", run).await?;
    assert!(blue.claim(&red_review).await.is_err());
    let red_claim = red.claim(&red_review).await?;
    assert!(blue.record(&red_claim, json!("foreign")).await.is_err());
    red.record(&red_claim, json!("red result")).await?;
    assert_eq!(blue.advance("task", |_, _, _| panic!()).await?, blue_review);
    assert_eq!(red.advance("task", run).await?["step"], 1);
    Ok(())
}

#[tokio::test]
async fn learning_pins_use_latest_approved_activation_for_the_owner() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(dir.path().join("learning.sqlite3"))
        .create_if_missing(true);
    let db = SqlitePool::connect_with(options).await?;
    intelligence_database::sqlite(&db).await?;
    sqlx::query("INSERT INTO learning_owner VALUES (1, 'red')")
        .execute(&db)
        .await?;
    for (id, name, digest) in [
        ("old", "active", "a".repeat(64)),
        ("new", "active", "b".repeat(64)),
        ("disabled", "disabled", "c".repeat(64)),
    ] {
        sqlx::query("INSERT INTO proposals VALUES (?, ?, '', ?, '', 0, 'approved')")
            .bind(id)
            .bind(name)
            .bind(digest)
            .execute(&db)
            .await?;
    }
    sqlx::query(
        "INSERT INTO activations VALUES
        (1, 'active', 'old'), (2, 'active', 'new'),
        (3, 'disabled', 'disabled'), (4, 'disabled', NULL)",
    )
    .execute(&db)
    .await?;
    db.close().await;

    let reviewed = json!({"run":{"status":"Approval","pending":[{"name":"skill_list","args":{}}]}});
    let review = |config| Review {
        principal: "sam",
        endpoint: "https://example.invalid",
        run_id: "run",
        reviewed: &reviewed,
        config,
        credentials: &[],
    };
    let config = |tenant| json!({"tenant":tenant,"learning":{"directory":dir.path()}});
    let rules = |tenant| json!({"tenant":tenant,"version":"v1","grants":{"sam":{"skill_list":30}}});
    let red = Policy::new("red", &[42; 32], || Ok(rules("red")))?;
    let red_config = config("red");
    let red_review = review(&red_config);
    let approval = red.issue(&red_review).await?;
    let (effective, _) = red.verify(&approval, &red_review).await?;
    let digest = "b".repeat(64);
    assert_eq!(
        effective["skills"],
        json!({
            "active": {"path":dir.path().join("versions").join(&digest).join("SKILL.md"),"sha256":digest}
        })
    );

    let blue = Policy::new("blue", &[42; 32], || Ok(rules("blue")))?;
    assert!(blue.issue(&review(&config("blue"))).await.is_err());
    Ok(())
}
