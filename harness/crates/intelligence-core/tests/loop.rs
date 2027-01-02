use intelligence_core::{
    Command, Effect, Run, Status,
    provider::{End, Reply},
    routing::Caller,
    usage::Usage,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::LazyLock};

fn caller(space: &str) -> Caller<'_> {
    static ROUTES: LazyLock<BTreeSet<String>> =
        LazyLock::new(|| ["default", "analysis", "review"].map(String::from).into());
    Caller {
        space,
        routes: &ROUTES,
    }
}

fn used(total: Option<u64>, end: End) -> Command {
    let usage = Usage {
        total_tokens: total,
        ..Usage::default()
    };
    Command::Model {
        reply: Reply { usage, end },
    }
}
fn model(message: Value) -> Command {
    used(Some(17), End::Answered(message))
}

fn call(id: &str, name: &str, args: Value) -> Value {
    json!({"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}})
}

#[test]
fn resume_approved_write_and_delegate() {
    let mut run = Run::new("save and analyze".into()).unwrap();
    run.apply(model(json!({"tool_calls":[
        call("a","memory_put",json!({"key":"memo","value":"hello"})),
        call("b","delegate",json!({"goal":"translate hello"}))
    ]})))
    .unwrap();
    assert!(run.effect().is_none());
    assert!(
        run.apply(Command::Tool {
            output: "forged".into()
        })
        .is_err()
    );
    run.apply(Command::Approve).unwrap();
    let Some(Effect::Tool { key, .. }) = run.effect() else {
        panic!()
    };
    run.apply(Command::Fail {
        error: "timeout".into(),
    })
    .unwrap();
    let mut run: Run = serde_json::from_value(json!(run)).unwrap();
    run.apply(Command::Retry).unwrap();
    assert!(matches!(run.effect(),Some(Effect::Tool{key:again,..}) if again==key));
    run.apply(Command::Tool {
        output: "saved".into(),
    })
    .unwrap();
    let Some(Effect::Model { body }) = run.effect() else {
        panic!()
    };
    assert_eq!(
        body["messages"],
        json!([{"role":"user","content":"translate hello"}])
    );
    run.apply(model(json!({"content":"안녕"}))).unwrap();
    let Some(Effect::Model { body }) = run.effect() else {
        panic!()
    };
    assert_eq!(body["messages"][3]["content"], "saved");
    assert_eq!(body["messages"][4]["content"], "안녕");
    run.apply(model(json!({"content":"done"}))).unwrap();
    assert!(matches!(&run.status,Status::Completed(s) if s=="done"));
    assert_eq!(run.tokens, 51);
    assert!(run.apply(Command::Cancel).is_err());
}

/// The run after a message that nobody can use: paid for, failed and otherwise as before.
fn refuses(run: &Run, message: Value) {
    let mut after = run.clone();
    after.apply(model(message)).unwrap();
    assert!(matches!(after.status, Status::Failed(_)));
    assert_eq!(
        (after.tokens, after.steps),
        (run.tokens + 17, run.steps + 1)
    );
    assert_eq!(after.usage.len(), run.usage.len() + 1);
    for field in ["messages", "pending", "child"] {
        assert_eq!(json!(after)[field], json!(run)[field]);
    }
}

#[test]
fn an_invalid_batch_is_paid_for_and_none_of_it_runs() {
    let mut run = Run::new("read".into()).unwrap();
    let read = call("1", "memory_get", json!({"key":"x"}));
    for other in [
        read.clone(),
        call("2", "unknown", json!({})),
        call("2", "memory_get", json!({"key":1})),
    ] {
        refuses(&run, json!({"tool_calls":[read,other]}));
    }
    refuses(&run, json!({"tool_calls":"x"}));
    refuses(&run, json!({"content":" "}));
    refuses(&run, json!({"content":"x".repeat(128 * 1024 + 1)}));
    run.apply(Command::Cancel).unwrap();
    assert!(run.effect().is_none());
    assert!(run.apply(Command::Retry).is_err());
}

#[test]
fn what_a_call_used_counts_however_it_ended() {
    let after = |command| {
        let mut run = Run::new("ask".into()).unwrap();
        run.apply(command).unwrap();
        let status = json!(run.status);
        (
            status,
            run.steps,
            run.tokens,
            run.unmetered_requests,
            run.usage.len(),
        )
    };
    let why = || "why".to_string();
    let failed = json!({"Failed":"why"});
    assert_eq!(
        after(used(Some(9), End::Rejected(why()))),
        (failed.clone(), 1, 9, 0, 1)
    );
    assert_eq!(
        after(used(None, End::Rejected(why()))),
        (failed.clone(), 1, 0, 1, 1)
    );
    assert_eq!(after(used(None, End::Failed(why()))), (failed, 1, 0, 0, 0));
    assert_eq!(
        after(used(None, End::Uncertain)),
        (json!("Unknown"), 1, 0, 1, 0)
    );
    assert_eq!(
        after(used(Some(9), End::Uncertain)),
        (json!("Unknown"), 1, 9, 1, 0)
    );
}

#[test]
fn enforce_budget_before_side_effect() {
    let mut run = Run::new("read".into()).unwrap();
    let message = json!({"tool_calls":[call("1", "memory_get", json!({"key":"x"}))]});
    run.apply(used(Some(100_000), End::Answered(message)))
        .unwrap();
    assert!(matches!(run.status, Status::Exhausted));
    assert!(run.effect().is_none());
}

#[test]
fn compaction_preserves_goal_and_whole_call_groups() {
    let mut run = Run::new("collect".into()).unwrap();
    for i in 0..40 {
        run.apply(model(
            json!({"tool_calls":[call(&format!("id{i}"),"memory_get",json!({"key":"a"}))]}),
        ))
        .unwrap();
        run.apply(Command::Tool {
            output: "x".repeat(8192),
        })
        .unwrap();
    }
    assert!(run.omitted_messages > 0);
    let Some(Effect::Model { body }) = run.effect() else {
        panic!()
    };
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages[1]["content"], "collect");
    for group in messages[2..].chunks(2) {
        assert_eq!(group[0]["tool_calls"][0]["id"], group[1]["tool_call_id"]);
    }
    assert_eq!(messages.last().unwrap()["tool_call_id"], "id39");
}

#[test]
fn external_dispatch_is_claimed_once_and_never_automatically_retried() {
    let mut run = Run::new("report".into()).unwrap();
    run.apply(model(json!({"tool_calls":[call("a","github_issue",json!({"title":"title","body":"description"}))]}))).unwrap();
    assert!(matches!(run.status, Status::Approval));
    let mut rejected = run.clone();
    rejected.apply(Command::Reject).unwrap();
    assert!(matches!(rejected.effect(), Some(Effect::Model { .. })));
    run.apply(Command::Approve).unwrap();
    let mut restored: Run = serde_json::from_value(json!(run)).unwrap();
    assert!(matches!(restored.status, Status::External));
    assert!(restored.effect().is_none());
    assert!(restored.apply(Command::Retry).is_err());
    assert!(restored.apply(Command::Approve).is_err());
    let receipt = Command::Receipt {
        output: "created".into(),
    };
    restored.apply(receipt.clone()).unwrap();
    assert!(restored.apply(receipt).is_err());
    assert!(matches!(restored.effect(), Some(Effect::Model { .. })));
}

#[test]
fn a_lost_effect_waits_for_a_decision_and_counts_the_model_call() {
    let run = Run::new("ask".into()).unwrap().started();
    assert!(run.effect().is_none());
    for command in [
        Command::Retry,
        Command::Cancel,
        model(json!({"content":"x"})),
    ] {
        assert!(run.clone().apply(command).is_err());
    }
    let mut lost: Run = serde_json::from_value(json!(run)).unwrap();
    lost.apply(Command::Lose).unwrap();
    assert!(matches!(lost.status, Status::Unknown));
    assert!(lost.effect().is_none());
    assert_eq!((lost.steps, lost.unmetered_requests), (1, 1));
    assert!(lost.apply(model(json!({"content":"late"}))).is_err());
    lost.clone().apply(Command::Cancel).unwrap();
    lost.apply(Command::Retry).unwrap();
    assert!(matches!(lost.effect(), Some(Effect::Model { .. })));

    // A lost tool is no model call.
    let read = call("a", "memory_get", json!({"key":"note"}));
    lost.apply(model(json!({"tool_calls":[read]}))).unwrap();
    lost.apply(Command::Lose).unwrap();
    assert_eq!((lost.steps, lost.unmetered_requests), (3, 1));
}

#[test]
fn manual_compaction_keeps_latest_group_and_refuses_pending_work() {
    let mut run = Run::new("collect".into()).unwrap();
    for id in ["first", "second"] {
        run.apply(model(
            json!({"tool_calls":[call(id,"memory_get",json!({"key":"note"}))]}),
        ))
        .unwrap();
        assert!(run.apply(Command::Compact).is_err());
        run.apply(Command::Tool {
            output: "data".into(),
        })
        .unwrap();
    }
    run.apply(Command::Compact).unwrap();
    assert_eq!(run.omitted_messages, 2);
    assert_eq!(json!(run)["messages"][3]["tool_call_id"], "second");
    assert!(run.apply(Command::Compact).is_err());
}

#[test]
fn catalog_pins_delegates_and_rejects_changed_permissions() {
    use intelligence_core::routing::Catalog;
    let entry = json!({"alias":"analysis","tenants":["demo"],
        "primary":{"provider":"openrouter","model":"main","fallback":"backup","max_tokens":512},
        "delegate":{"provider":"openrouter","model":"small","max_tokens":128}});
    let load = |value: Value| Catalog::load(&value.to_string());
    let catalog = load(json!([entry])).unwrap();
    assert!(load(json!([entry, entry])).is_err());
    assert!(catalog.select(caller("other"), Some("analysis")).is_none());
    assert!(catalog.select(caller("demo"), None).is_none());
    let unlisted = Caller {
        space: "demo",
        routes: &["default".into()].into(),
    };
    assert!(catalog.select(unlisted, Some("analysis")).is_none());
    let mut run = Run::new("collect".into()).unwrap();
    run.route = catalog.select(caller("demo"), Some("analysis"));
    assert_eq!(run.target().unwrap().fallback.as_deref(), Some("backup"));
    run.apply(model(
        json!({"tool_calls":[call("d","delegate",json!({"goal":"consider"}))]}),
    ))
    .unwrap();
    let mut restored: Run = serde_json::from_value(json!(run)).unwrap();
    assert!(catalog.check(caller("demo"), &mut restored));
    assert!(!catalog.check(caller("other"), &mut restored));
    assert!(!catalog.check(unlisted, &mut restored));
    assert_eq!(restored.target().unwrap().model, "small");
    let Some(Effect::Model { body }) = restored.effect() else {
        panic!()
    };
    assert_eq!(body["max_tokens"], 128);
    assert!(body.get("tools").is_none());
    let mut changed = entry.clone();
    changed["primary"]["fallback"] = json!("different");
    assert!(
        !load(json!([changed]))
            .unwrap()
            .check(caller("demo"), &mut restored)
    );
    let mut unnamed = entry.clone();
    unnamed["delegate"]
        .as_object_mut()
        .unwrap()
        .remove("provider");
    assert!(load(json!([unnamed])).is_err());
    for (limit, valid) in [(0, false), (1, true), (16_384, true), (16_385, false)] {
        changed["delegate"]["max_tokens"] = json!(limit);
        assert_eq!(load(json!([changed])).is_ok(), valid, "{limit}");
    }
}

#[test]
fn completion_settings_are_pinned_and_fallback_is_limited() {
    use intelligence_core::routing::Target;
    let target: Target = serde_json::from_value(
        json!({"provider":"anthropic","model":"basic","max_tokens":42,"fallback":"backup"}),
    )
    .unwrap();
    let mut body = json!({"max_tokens":500,"stream":true});
    target.prepare(&mut body).unwrap();
    assert_eq!(
        body,
        json!({"model":"basic","max_tokens":42,"stream":false})
    );
    let fallback = |status, body: &[u8]| {
        let reply = target.provider.reply("basic", status, body);
        target.fallback_for(&reply)
    };
    for status in [429, 503, 529] {
        assert_eq!(fallback(status, b""), Some("backup"));
        let timeout = br#"{"error":{"type":"timeout_error"}}"#;
        assert_eq!(fallback(status, timeout), None);
    }
    // After these the first model may have run, or a second one would answer the same.
    for status in [200, 400, 401, 403, 408, 413, 500, 502, 504, 524] {
        assert_eq!(fallback(status, b""), None, "{status}");
    }
    assert!(
        serde_json::from_value::<Target>(
            json!({"provider":"anthropic","model":"basic","max_tokens":42,"reasoning_effort":"unknown"})
        )
        .is_err()
    );
}

#[test]
fn route_restricts_the_whole_batch_and_rechecks_restored_calls() {
    use intelligence_core::routing::Catalog;
    let load = |tools: Value| {
        Catalog::load(&json!([{"alias":"default","tenants":["demo"],"tools":tools,
        "primary":{"provider":"openrouter","model":"main","max_tokens":500},"delegate":{"provider":"openrouter","model":"helper","max_tokens":100}}]).to_string())
    };
    for invalid in [json!(null), json!(["unknown"]), json!(["browse", "browse"])] {
        assert!(load(invalid).is_err());
    }
    let catalog = load(json!(["memory_get"])).unwrap();
    let mut run = Run::new("read".into()).unwrap();
    assert!(catalog.check(caller("demo"), &mut run));
    let Some(Effect::Model { body }) = run.effect() else {
        panic!()
    };
    assert_eq!(body["tools"].as_array().unwrap().len(), 1);
    assert_eq!(body["tools"][0]["function"]["name"], "memory_get");
    let get = call("a", "memory_get", json!({"key":"note"}));
    let write = call("b", "memory_put", json!({"key":"note","value":"new"}));
    refuses(&run, json!({"tool_calls":[get,write]}));
    run.apply(model(json!({"tool_calls":[get]}))).unwrap();
    let mut restored: Run = serde_json::from_value(json!(run)).unwrap();
    assert!(catalog.check(caller("demo"), &mut restored));
    let none = load(json!([])).unwrap();
    assert!(!none.check(caller("demo"), &mut restored));
    restored.route = None;
    assert!(!none.check(caller("demo"), &mut restored));
    let mut empty = Run::new("plain".into()).unwrap();
    assert!(none.check(caller("demo"), &mut empty));
    let Some(Effect::Model { body }) = empty.effect() else {
        panic!()
    };
    assert!(body.get("tools").is_none());
}

#[test]
fn child_read_is_pinned_bounded_and_rechecked_after_resume() {
    use intelligence_core::routing::Catalog;
    let config = json!([{"alias":"review","tenants":["alice"],"primary":{"provider":"openrouter","model":"main","max_tokens":128},"delegate":{"provider":"openrouter","model":"helper","max_tokens":128},"tools":["delegate","memory_get"],"delegate_tools":["memory_get"]}]);
    let catalog = |config: Value| Catalog::load(&config.to_string()).unwrap();
    let mut run = Run::new("review".into()).unwrap();
    run.route = catalog(config.clone()).select(caller("alice"), Some("review"));
    let ask = |name: &str, args: Value| model(json!({"tool_calls":[call("x",name,args)]}));
    run.apply(ask("delegate", json!({"goal":"review"})))
        .unwrap();
    let calls = |name: &str| json!({"tool_calls":[call("x", name, json!({"key":"x"}))]});
    refuses(&run, calls("artifact_get"));
    let two = json!([
        call("x", "memory_get", json!({"key":"x"})),
        call("y", "memory_get", json!({"key":"x"}))
    ]);
    refuses(&run, json!({"tool_calls":two}));
    run.apply(ask("memory_get", json!({"key":"x"}))).unwrap();
    let mut run: Run = serde_json::from_value(json!(run)).unwrap();
    let mut revoked = config.clone();
    revoked[0]["delegate_tools"] = json!([]);
    assert!(!catalog(revoked).check(caller("alice"), &mut run));
    assert!(catalog(config).check(caller("alice"), &mut run));
    assert!(matches!(run.effect(),Some(Effect::Tool{name,..}) if name=="memory_get"));
    run.apply(Command::Tool {
        output: "note".into(),
    })
    .unwrap();
    assert!(
        matches!(run.effect(),Some(Effect::Model{body}) if body["messages"][2]["content"]=="note" && body["tool_choice"]=="none")
    );
    refuses(&run, calls("memory_get"));
    run.apply(model(json!({"content":"reviewed"}))).unwrap();
    assert_eq!(run.target().unwrap().model, "main");
}

#[test]
fn restored_external_receipt_keeps_structured_confirmation() {
    let mut run = Run::new("Prepare a report".into()).unwrap();
    let args = json!({"server":"desk","tool":"reserve","input":"{}"});
    run.apply(model(json!({"tool_calls":[call("a","mcp_call",args)]})))
        .unwrap();
    run.apply(Command::Approve).unwrap();
    let mut restored: Run = serde_json::from_value(json!(run)).unwrap();
    let receipt = json!({"details":"x".repeat(9000),"reservation_id":"confirmed-42"}).to_string();
    restored
        .apply(Command::Receipt {
            output: receipt.clone(),
        })
        .unwrap();
    let Some(Effect::Model { body }) = restored.effect() else {
        panic!()
    };
    let output = body["messages"][3]["content"].as_str().unwrap();
    assert_eq!(output.len(), receipt.len());
    assert_eq!(output, receipt);
    assert_eq!(
        serde_json::from_str::<Value>(output).unwrap()["reservation_id"],
        "confirmed-42"
    );
}

#[test]
fn pending_action_tracks_only_the_blocked_front_call() {
    let mut run = Run::new("save and reserve".into()).unwrap();
    let memo = json!({"key":"memo","value":"hello"});
    let booking = json!({"server":"desk","tool":"reserve","input":"{}"});
    run.apply(model(json!({"tool_calls":[
        call("first","memory_put",memo.clone()),
        call("second","mcp_call",booking.clone())
    ]})))
    .unwrap();
    let action = run.pending_action().unwrap();
    assert_eq!(
        (action.id, action.name, action.arguments),
        ("first", "memory_put", &memo)
    );
    assert!(run.effect().is_none());
    run.apply(Command::Approve).unwrap();
    assert!(run.pending_action().is_none());
    run.apply(Command::Tool {
        output: "x".repeat(9000),
    })
    .unwrap();
    for status in [Status::Approval, Status::External] {
        if matches!(status, Status::External) {
            run.apply(Command::Approve).unwrap();
        }
        run = serde_json::from_value(json!(run)).unwrap();
        let action = run.pending_action().unwrap();
        assert_eq!(
            (action.id, action.name, action.arguments),
            ("second", "mcp_call", &booking)
        );
        assert!(run.effect().is_none());
    }
    let receipt = format!("{}confirmed #42", "x".repeat(16384 - "confirmed #42".len()));
    run.apply(Command::Receipt {
        output: receipt.clone(),
    })
    .unwrap();
    assert!(run.pending_action().is_none());
    let Some(Effect::Model { body }) = run.effect() else {
        panic!()
    };
    assert_eq!(body["messages"][3]["content"], "x".repeat(8192));
    assert_eq!(body["messages"][4]["content"], receipt);
    run.apply(model(json!({"content":"done"}))).unwrap();
    assert!(run.pending_action().is_none());
}
