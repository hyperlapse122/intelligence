use intelligence_core::{
    Command, Effect, Run,
    provider::{Provider, embedding},
    routing::Route,
    stream::Completion,
};
use serde_json::{Value, json};

fn route(provider: &str) -> Route {
    serde_json::from_value(json!({"alias":"r","tools":["memory_get","artifact_get","delegate"],
        "delegate_tools":["memory_get"],
        "primary":{"provider":provider,"model":"m","fallback":"n","max_tokens":512,"reasoning_effort":"high"},
        "delegate":{"provider":provider,"model":"d","max_tokens":128}})).unwrap()
}
fn routed(provider: &str) -> Run {
    let mut run = Run::new("goal".into()).unwrap();
    run.route = Some(route(provider));
    run
}
fn request(run: &Run) -> Value {
    let Some(Effect::Model { mut body }) = run.effect() else {
        panic!()
    };
    let target = run.target().unwrap();
    target.prepare(&mut body).unwrap();
    target.provider.encode(&body).unwrap()
}
fn tool_reply() -> Value {
    json!({"model":"m-2026","stop_reason":"tool_use","content":[
        {"type":"thinking","thinking":"","signature":"s=="},
        {"type":"text","text":"Reading."},
        {"type":"tool_use","id":"a","name":"memory_get","input":{"key":"k"}},
        {"type":"tool_use","id":"b","name":"artifact_get","input":{"key":"k"}}],
        "usage":{"input_tokens":5,"cache_read_input_tokens":90,"cache_creation_input_tokens":3,"output_tokens":7}})
}
fn looped(provider: Provider, reply: Value) -> Run {
    let name = json!(provider);
    let mut run = routed(name.as_str().unwrap());
    request(&run);
    run.apply(Command::Model {
        response: provider.decode("m", &reply).unwrap(),
    })
    .unwrap();
    while matches!(run.effect(), Some(Effect::Tool { .. })) {
        run.apply(Command::Tool {
            output: "out".into(),
        })
        .unwrap();
    }
    run
}

#[test]
fn anthropic_tool_loop_returns_the_turn_unchanged() {
    let run = looped(Provider::Anthropic, tool_reply());
    let run: Run = serde_json::from_value(json!(run)).unwrap();
    assert_eq!((run.tokens, run.usage[0].prompt_tokens), (105, Some(98)));
    let body = request(&run);
    assert_eq!(
        body["messages"],
        json!([
        {"role":"user","content":"goal"},
        {"role":"assistant","content":tool_reply()["content"]},
        {"role":"user","content":[
            {"type":"tool_result","tool_use_id":"a","content":"out"},
            {"type":"tool_result","tool_use_id":"b","content":"out"}]}])
    );
    assert!(body["system"].as_str().unwrap().starts_with("Work toward"));
    assert_eq!(body["output_config"], json!({"effort":"high"}));
    assert_eq!(body["max_tokens"], 512);
    assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
    assert!(body.get("thinking").is_none() && body.get("reasoning_effort").is_none());
}

#[test]
fn editing_history_drops_all_reasoning() {
    for edit in [
        Command::Steer {
            instruction: "new".into(),
        },
        Command::Fail { error: "x".into() },
    ] {
        let mut run = looped(Provider::Anthropic, tool_reply());
        let failed = matches!(edit, Command::Fail { .. });
        run.apply(edit).unwrap();
        if failed {
            run.apply(Command::Retry).unwrap();
        }
        let body = request(&run);
        assert!(!body.to_string().contains("signature"));
        assert_eq!(
            body["messages"][1]["content"][0],
            json!({"type":"tool_use","id":"a","name":"memory_get","input":{"key":"k"}})
        );
    }
    let mut run = looped(Provider::Anthropic, tool_reply());
    run.deliver("next".into());
    assert!(
        request(&run).to_string().contains("signature"),
        "an appended message changes no earlier one"
    );
    let answer = json!({"stop_reason":"end_turn","content":[{"type":"thinking","thinking":"","signature":"end"},{"type":"text","text":"done"}]});
    run.apply(Command::Model {
        response: Provider::Anthropic.decode("m", &answer).unwrap(),
    })
    .unwrap();
    run.deliver("more".into());
    let body = request(&run);
    assert!(!body.to_string().contains("signature"));
    assert_eq!(
        body["messages"].as_array().unwrap().last().unwrap(),
        &json!({"role":"user","content":"more"})
    );
}

#[test]
fn compaction_drops_reasoning_only_when_it_removes_messages() {
    let mut run = looped(Provider::Anthropic, tool_reply());
    assert!(run.apply(Command::Compact).is_err());
    assert!(request(&run).to_string().contains("signature"));
    run.apply(Command::Model {
        response: Provider::Anthropic.decode("m", &tool_reply()).unwrap(),
    })
    .unwrap();
    while matches!(run.effect(), Some(Effect::Tool { .. })) {
        run.apply(Command::Tool {
            output: "out".into(),
        })
        .unwrap();
    }
    run.apply(Command::Compact).unwrap();
    assert!(!request(&run).to_string().contains("signature"));
}

#[test]
fn delegate_follow_up_starts_like_its_first_request() {
    let mut run = routed("anthropic");
    let reply = |name: &str, input: Value| {
        Provider::Anthropic.decode("d", &json!({"stop_reason":"tool_use","content":[
        {"type":"thinking","thinking":"","signature":"d=="},{"type":"tool_use","id":"x","name":name,"input":input}]})).unwrap()
    };
    run.apply(Command::Model {
        response: reply("delegate", json!({"goal":"sub"})),
    })
    .unwrap();
    let first = request(&run);
    run.apply(Command::Model {
        response: reply("memory_get", json!({"key":"k"})),
    })
    .unwrap();
    run.apply(Command::Tool {
        output: "out".into(),
    })
    .unwrap();
    let second = request(&run);
    assert_eq!(first["tools"], second["tools"]);
    assert_eq!(first["messages"][0], second["messages"][0]);
    assert_eq!(second["messages"][1]["content"][0]["signature"], "d==");
    assert_eq!(second["tool_choice"], json!({"type":"none"}));
}

#[test]
fn openrouter_returns_the_reasoning_of_the_same_model_only() {
    let details = json!([{"type":"reasoning.encrypted","data":"zz"}]);
    let reply = json!({"model":"up/m","choices":[{"finish_reason":"tool_calls","message":{"content":null,"reasoning_details":details,
        "tool_calls":[{"id":"a","type":"function","function":{"name":"memory_get","arguments":"{\"key\":\"k\"}"}}]}}],"usage":{"total_tokens":9}});
    let run = looped(Provider::OpenRouter, reply);
    let body = request(&run);
    assert_eq!(body["reasoning"], json!({"effort":"high"}));
    assert_eq!(body["max_completion_tokens"], 512);
    assert_eq!(body["messages"][2]["reasoning_details"], details);
    assert!(!body.to_string().contains("replay"));
    let Some(Effect::Model { mut body }) = run.effect() else {
        panic!()
    };
    run.target().unwrap().prepare(&mut body).unwrap();
    body["model"] = json!("n");
    assert!(
        !Provider::OpenRouter
            .encode(&body)
            .unwrap()
            .to_string()
            .contains("reasoning_details")
    );
}

#[test]
fn stop_reasons_and_late_errors() {
    for (reason, want) in [
        ("end_turn", Ok("stop")),
        ("stop_sequence", Ok("stop")),
        ("max_tokens", Ok("length")),
        ("model_context_window_exceeded", Ok("length")),
        ("refusal", Err("The model declined the request")),
        ("pause_turn", Err("Unknown stop reason")),
        ("schema_enforcement_failed", Err("Unknown stop reason")),
        ("new", Err("Unknown stop reason")),
    ] {
        let got = Provider::Anthropic.decode(
            "m",
            &json!({"content":[{"type":"text","text":"t"}],"stop_reason":reason}),
        );
        assert_eq!(
            got.map(|v| v["choices"][0]["finish_reason"].clone()),
            want.map(|v| json!(v))
        );
    }
    for reply in [
        json!({"error":{"code":502}}),
        json!({"choices":[{"error":{"code":502},"finish_reason":"error"}]}),
        json!({"choices":[{"finish_reason":"content_filter","message":{"content":"x"}}]}),
    ] {
        assert!(Provider::OpenRouter.decode("m", &reply).is_err());
    }
    let body = br#"{"type":"error","error":{"type":"overloaded_error","message":"secret prompt"}}"#;
    assert_eq!(
        Provider::Anthropic.failure(529, body),
        "Upstream returned HTTP 529 (overloaded_error)"
    );
    assert_eq!(
        Provider::OpenRouter.failure(502, b"<html>"),
        "Upstream returned HTTP 502"
    );
    assert!([408, 504, 524].into_iter().all(Provider::uncertain));
    assert!(
        ![400, 401, 429, 500, 502, 503, 529]
            .into_iter()
            .any(Provider::uncertain)
    );
}

fn events(list: &[Value]) -> String {
    list.iter()
        .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
        .collect()
}
#[test]
fn anthropic_stream() {
    let head = [
        json!({"type":"message_start","message":{"model":"m","usage":{"input_tokens":4,"cache_read_input_tokens":6,"output_tokens":1}}}),
        json!({"type":"ping"}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking"}}),
        json!({"type":"content_block_delta","delta":{"type":"signature_delta","signature":"s"}}),
        json!({"type":"later"}),
        json!({"type":"content_block_delta","delta":{"type":"text_delta","text":"안녕"}}),
    ];
    let end = |reason: &str| {
        vec![
            json!({"type":"message_delta","delta":{"stop_reason":reason},"usage":{"output_tokens":20}}),
            json!({"type":"message_stop"}),
        ]
    };
    let run = |tail: Vec<Value>| {
        let mut c = Completion::new(Provider::Anthropic);
        let mut text = String::new();
        for b in events(&[head.to_vec(), tail].concat()).as_bytes() {
            text += &c.push(&[*b])?;
        }
        c.finish().map(|v| (text, v))
    };
    let (text, reply) = run(end("end_turn")).unwrap();
    assert_eq!(text, "안녕");
    assert_eq!(
        reply["usage"],
        json!({"prompt_tokens":10,"completion_tokens":20,"total_tokens":30})
    );
    assert_eq!(run(vec![]).unwrap_err(), "Interrupted stream");
    assert_eq!(run(end("max_tokens")).unwrap_err(), "Incomplete answer");
    assert!(run(end("refusal")).is_err());
    assert_eq!(
        run(vec![
            json!({"type":"error","error":{"type":"overloaded_error"}})
        ])
        .unwrap_err(),
        "Provider stream error"
    );
    assert!(
        run(vec![
            json!({"type":"content_block_start","content_block":{"type":"tool_use"}})
        ])
        .is_err()
    );
}
#[test]
fn openrouter_stream_tolerates_comments_and_late_usage() {
    let stop = json!({"choices":[{"delta":{"content":"hi"},"finish_reason":"stop"}]});
    for late in [
        json!({"choices":[],"usage":{"total_tokens":3}}),
        json!({"choices":[{"delta":{"content":""},"finish_reason":null}],"usage":{"total_tokens":3}}),
    ] {
        let mut c = Completion::new(Provider::OpenRouter);
        c.push(
            format!(": OPENROUTER PROCESSING\n\ndata: {stop}\n\ndata: {late}\n\ndata: [DONE]\n\n")
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(c.finish().unwrap()["usage"]["total_tokens"], 3);
    }
    let mut c = Completion::new(Provider::OpenRouter);
    let bad =
        json!({"error":{"code":502},"choices":[{"delta":{"content":""},"finish_reason":"error"}]});
    assert_eq!(
        c.push(format!("data: {bad}\n").as_bytes()).unwrap_err(),
        "Provider stream error"
    );
}

#[test]
fn openrouter_may_not_collect_any_prompt() {
    let deny = json!({"data_collection":"deny"});
    let mut run = routed("openrouter");
    let Some(Effect::Model { mut body }) = run.effect() else {
        panic!()
    };
    let target = run.target().unwrap().clone();
    target.prepare(&mut body).unwrap();
    for (model, stream) in [("m", false), ("m", true), ("n", false)] {
        body["model"] = json!(model);
        body["stream"] = json!(stream);
        assert_eq!(target.provider.encode(&body).unwrap()["provider"], deny);
    }
    let call = json!([{"id":"x","type":"function","function":{"name":"delegate","arguments":"{\"goal\":\"sub\"}"}}]);
    run.apply(Command::Model {
        response: json!({"choices":[{"message":{"tool_calls":call}}]}),
    })
    .unwrap();
    assert_eq!(request(&run)["provider"], deny, "a delegate");
    assert_eq!(embedding("e", "text", None)["provider"], deny);
    assert_eq!(embedding("e", "text", Some(768))["dimensions"], 768);
}

#[test]
fn anthropic_gets_no_field_of_another_protocol() {
    let body = request(&routed("anthropic"));
    for field in [
        "provider",
        "max_completion_tokens",
        "temperature",
        "reasoning",
    ] {
        assert!(body.get(field).is_none(), "{field}");
    }
}
