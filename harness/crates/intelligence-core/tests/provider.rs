use intelligence_core::{
    Command, Effect, Run, Status,
    provider::{End, Provider, Reply, embedding},
    routing::Route,
    stream::Completion,
    usage::{Rates, Usage},
};
use serde_json::{Value, json};

/// What an answer may hold.
const TEXT_LIMIT: usize = 128 * 1024;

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
fn read(provider: Provider, model: &str, reply: &Value) -> Command {
    let reply = provider.reply(model, 200, reply.to_string().as_bytes());
    assert!(matches!(reply.end, End::Answered(_)), "{reply:?}");
    Command::Model { reply }
}
fn looped(provider: Provider, reply: Value) -> Run {
    let name = json!(provider);
    let mut run = routed(name.as_str().unwrap());
    request(&run);
    run.apply(read(provider, "m", &reply)).unwrap();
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
            json!(body["messages"][1]["content"].as_array().unwrap()[..2]),
            json!([{"type":"text","text":"Reading."},
                {"type":"tool_use","id":"a","name":"memory_get","input":{"key":"k"}}])
        );
    }
    let mut run = looped(Provider::Anthropic, tool_reply());
    run.deliver("next".into());
    assert!(
        request(&run).to_string().contains("signature"),
        "an appended message changes no earlier one"
    );
    let answer = json!({"stop_reason":"end_turn","content":[{"type":"thinking","thinking":"","signature":"end"},{"type":"text","text":"done"}]});
    run.apply(read(Provider::Anthropic, "m", &answer)).unwrap();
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
    run.apply(read(Provider::Anthropic, "m", &tool_reply()))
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
        read(
            Provider::Anthropic,
            "d",
            &json!({"stop_reason":"tool_use","content":[
            {"type":"thinking","thinking":"","signature":"d=="},{"type":"text","text":"Looking."},
            {"type":"tool_use","id":"x","name":name,"input":input}]}),
        )
    };
    run.apply(reply("delegate", json!({"goal":"sub"}))).unwrap();
    let first = request(&run);
    run.apply(reply("memory_get", json!({"key":"k"}))).unwrap();
    run.apply(Command::Tool {
        output: "out".into(),
    })
    .unwrap();
    let second = request(&run);
    assert_eq!(first["tools"], second["tools"]);
    assert_eq!(first["messages"][0], second["messages"][0]);
    assert_eq!(second["messages"][1]["content"][0]["signature"], "d==");
    assert_eq!(second["tool_choice"], json!({"type":"none"}));
    run.apply(Command::Fail { error: "x".into() }).unwrap();
    run.apply(Command::Retry).unwrap();
    let text = json!({"type":"text","text":"Looking."});
    assert_eq!(request(&run)["messages"][1]["content"][0], text);
}

#[test]
fn openrouter_returns_the_reasoning_of_the_same_model_only() {
    let details = json!([{"type":"reasoning.encrypted","data":"zz"}]);
    // The details are exact, so the text beside them is not sent as well.
    for (reasoning, field) in [
        (
            json!({"reasoning_details":details,"reasoning":"why"}),
            "reasoning_details",
        ),
        (json!({"reasoning":"why"}), "reasoning"),
        (
            json!({"reasoning":"why","reasoning_details":[]}),
            "reasoning",
        ),
        (
            json!({"reasoning":null,"reasoning_content":"why"}),
            "reasoning_content",
        ),
    ] {
        let mut message = json!({"content":"Reading.","tool_calls":[
            {"id":"a","type":"function","function":{"name":"memory_get","arguments":"{\"key\":\"k\"}"}}]});
        for (name, value) in reasoning.as_object().unwrap() {
            message[name] = value.clone();
        }
        let sent = message.clone();
        let reply = json!({"model":"up/m","choices":[{"finish_reason":"tool_calls","message":message}],"usage":{"total_tokens":9}});
        let run = looped(Provider::OpenRouter, reply);
        let body = request(&run);
        assert_eq!(body["reasoning"], json!({"effort":"high"}));
        assert_eq!(body["max_completion_tokens"], 512);
        let plain =
            json!({"role":"assistant","content":"Reading.","tool_calls":sent["tool_calls"]});
        let mut want = plain.clone();
        want[field] = sent[field].clone();
        assert_eq!(body["messages"][2], want);
        let Some(Effect::Model { mut body }) = run.effect() else {
            panic!()
        };
        run.target().unwrap().prepare(&mut body).unwrap();
        body["model"] = json!("n");
        let other = Provider::OpenRouter.encode(&body).unwrap();
        assert_eq!(other["messages"][2], plain);
    }
}

fn end(reply: Reply) -> Value {
    json!(reply.end)
}
fn rejected(reason: &str) -> Value {
    json!({"Rejected":reason})
}

#[test]
fn stop_reasons() {
    for (reason, want) in [
        ("max_tokens", "truncated completion"),
        ("model_context_window_exceeded", "truncated completion"),
        ("refusal", "The model declined the request"),
        ("pause_turn", "Unknown stop reason"),
        ("schema_enforcement_failed", "Unknown stop reason"),
        ("new", "Unknown stop reason"),
    ] {
        let body = json!({"model":"m","content":[],"stop_reason":reason,"usage":{"input_tokens":2,"output_tokens":3}});
        let reply = Provider::Anthropic.reply("m", 200, body.to_string().as_bytes());
        assert_eq!(reply.usage.total_tokens, Some(5));
        assert_eq!(end(reply), rejected(want));
    }
    for reason in ["end_turn", "stop_sequence"] {
        let body = json!({"content":[{"type":"text","text":"t"}],"stop_reason":reason});
        read(Provider::Anthropic, "m", &body);
    }
    for (reason, want) in [
        ("length", "truncated completion"),
        ("content_filter", "The model declined the request"),
        ("new", "Unknown stop reason"),
    ] {
        let body = json!({"choices":[{"finish_reason":reason,"message":{"content":"x"}}],"usage":{"total_tokens":5}});
        let reply = Provider::OpenRouter.reply("m", 200, body.to_string().as_bytes());
        assert_eq!(reply.usage.total_tokens, Some(5));
        assert_eq!(end(reply), rejected(want));
    }
}

#[test]
fn only_an_error_status_says_that_no_model_ran() {
    use Provider::{Anthropic, OpenRouter};
    let uncertain = json!("Uncertain");
    for (provider, body) in [
        (OpenRouter, json!({"error":{"code":502}})),
        (
            OpenRouter,
            json!({"choices":[{"error":{"code":502},"finish_reason":"error","message":{}}]}),
        ),
        (
            OpenRouter,
            json!({"choices":[{"finish_reason":"error","message":{"content":"x"}}]}),
        ),
        (
            OpenRouter,
            json!({"error":{"code":400},"choices":[{"finish_reason":"stop","message":{"content":"x"}}]}),
        ),
        (OpenRouter, json!({"choices":[]})),
        (
            Anthropic,
            json!({"type":"error","error":{"type":"api_error"}}),
        ),
    ] {
        let reply = provider.reply("m", 200, body.to_string().as_bytes());
        assert_eq!(end(reply), uncertain, "{body}");
    }
    for provider in [Anthropic, OpenRouter] {
        for status in [408, 504, 524] {
            assert_eq!(end(provider.reply("m", status, b"")), uncertain);
        }
        // AI Gateway passed the request on and got no answer.
        for list in ["error", "errors"] {
            let body = |code: u32| json!({"success":false,list:[{"code":code}]}).to_string();
            let silent = provider.reply("m", 400, body(2005).as_bytes());
            assert_eq!(end(silent), uncertain);
            let other = provider.reply("m", 400, body(2044).as_bytes());
            assert_eq!(end(other), json!({"Failed":"Upstream returned HTTP 400"}));
        }
        for body in [&b""[..], b"<html>", br#"{"content":[{"type":"te"#] {
            assert_eq!(end(provider.reply("m", 200, body)), uncertain);
            for status in [400, 401, 429, 500, 502, 503, 529] {
                let end_of = if [429, 503, 529].contains(&status) {
                    "Busy"
                } else {
                    "Failed"
                };
                let want = json!({end_of:format!("Upstream returned HTTP {status}")});
                assert_eq!(end(provider.reply("m", status, body)), want);
            }
        }
    }
}

#[test]
fn an_error_shows_a_documented_kind_only() {
    use Provider::{Anthropic, OpenRouter};
    let error = |provider: Provider, kind: &str| {
        let body = match provider {
            Anthropic => json!({"error":{"type":kind,"message":"secret prompt"}}),
            OpenRouter => {
                json!({"error":{"message":"secret prompt","metadata":{"error_type":kind}}})
            }
        };
        end(provider.reply("m", 500, body.to_string().as_bytes()))
    };
    for (provider, kind) in [
        (Anthropic, "overloaded_error"),
        (OpenRouter, "provider_overloaded"),
    ] {
        let want = json!({"Failed":format!("Upstream returned HTTP 500 ({kind})")});
        assert_eq!(error(provider, kind), want);
        for other in ["odd_private_kind", "", "Overloaded_Error"] {
            let want = json!({"Failed":"Upstream returned HTTP 500"});
            assert_eq!(error(provider, other), want);
        }
    }
    assert_eq!(error(Anthropic, "timeout_error"), json!("Uncertain"));
    assert_eq!(error(OpenRouter, "timeout"), json!("Uncertain"));
}

#[test]
fn cached_input_has_its_own_price() {
    let rates = |read, write| Rates {
        input: 1_000_000,
        output: 5_000_000,
        cache_read: read,
        cache_write: write,
    };
    let full = rates(Some(100_000), Some(1_250_000));
    let bodies = [
        (
            Provider::Anthropic,
            json!({"content":[],"usage":{"input_tokens":10,"cache_read_input_tokens":100,"cache_creation_input_tokens":40,"output_tokens":7}}),
        ),
        (
            Provider::OpenRouter,
            json!({"usage":{"prompt_tokens":150,"completion_tokens":7,"total_tokens":157,"prompt_tokens_details":{"cached_tokens":100,"cache_write_tokens":40}}}),
        ),
    ];
    for (provider, body) in bodies {
        let usage = provider.reply("m", 200, body.to_string().as_bytes()).usage;
        assert_eq!(
            (usage.prompt_tokens, usage.total_tokens),
            (Some(150), Some(157))
        );
        assert_eq!(
            (usage.cache_read_tokens, usage.cache_write_tokens),
            (Some(100), Some(40))
        );
        assert_eq!(full.cost(&usage), Some(10 + 10 + 50 + 35));
        // Without a rate of its own a read costs as much as other input, and a write is unknown.
        assert_eq!(
            rates(None, full.cache_write).cost(&usage),
            Some(10 + 100 + 50 + 35)
        );
        assert_eq!(rates(full.cache_read, None).cost(&usage), None);
        let unwritten = Usage {
            cache_write_tokens: None,
            ..usage.clone()
        };
        assert_eq!(rates(None, None).cost(&unwritten), Some(150 + 35));
        let impossible = Usage {
            prompt_tokens: Some(139),
            ..usage
        };
        assert_eq!(full.cost(&impossible), None);
    }
    let one = Usage {
        prompt_tokens: Some(1),
        completion_tokens: Some(0),
        ..Usage::default()
    };
    let cheap = Rates {
        input: 1,
        output: 1,
        cache_read: None,
        cache_write: None,
    };
    assert_eq!(cheap.cost(&one), Some(1), "a part of a unit counts as one");
    assert_eq!(cheap.cost(&Usage::default()), None);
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
    let stop = json!({"type":"message_stop"});
    let tail = |reason: &str| {
        vec![
            json!({"type":"message_delta","delta":{"stop_reason":null},"usage":{"output_tokens":9,"input_tokens":null}}),
            json!({"type":"message_delta","delta":{"stop_reason":reason},"usage":{"output_tokens":20}}),
            json!({"type":"message_delta","delta":{},"usage":{"output_tokens":21}}),
            stop.clone(),
        ]
    };
    let run = |tail: Vec<Value>, after: &str| {
        let mut c = Completion::new(Provider::Anthropic);
        let mut text = String::new();
        for b in (events(&[head.to_vec(), tail].concat()) + after).as_bytes() {
            text += &c.push(&[*b]);
        }
        (text, c.finish())
    };
    // Nothing after the end marker matters, and the marker may lack its line break.
    for after in ["", "data: {\"type\":\"error\"}\n", "data: {\"broken"] {
        let (text, reply) = run(tail("end_turn"), after);
        assert_eq!(text, "안녕");
        assert_eq!(
            (
                reply.usage.prompt_tokens,
                reply.usage.completion_tokens,
                reply.usage.cache_read_tokens
            ),
            (Some(10), Some(21), Some(6))
        );
        assert!(matches!(reply.end, End::Answered(m) if m["content"] == "안녕"));
    }
    let mut c = Completion::new(Provider::Anthropic);
    c.push(
        events(&[head.to_vec(), tail("end_turn")].concat())
            .trim_end()
            .as_bytes(),
    );
    assert!(matches!(c.finish().end, End::Answered(_)));

    for (reason, want) in [
        ("max_tokens", "truncated completion"),
        ("refusal", "The model declined the request"),
        ("tool_use", "Unexpected stream action"),
    ] {
        let reply = run(tail(reason), "").1;
        assert_eq!(reply.usage.total_tokens, Some(31));
        assert_eq!(end(reply), rejected(want));
    }
    let tool = json!({"type":"content_block_start","content_block":{"type":"tool_use"}});
    let long = json!({"type":"content_block_delta","delta":{"type":"text_delta","text":"x".repeat(TEXT_LIMIT)}});
    for (event, want) in [
        (tool, "Unexpected stream action"),
        (long, "Answer too large"),
    ] {
        let (text, reply) = run([vec![event], tail("end_turn")].concat(), "");
        assert_eq!(
            (text.as_str(), reply.usage.total_tokens),
            ("안녕", Some(31))
        );
        assert_eq!(end(reply), rejected(want));
    }

    // Without the end marker nobody knows, whatever came before.
    let mut cut = tail("end_turn");
    cut.pop();
    let error = json!({"type":"error","error":{"type":"overloaded_error"}});
    for (tail, after) in [
        (vec![], ""),
        (cut.clone(), ""),
        (cut, "data: [DONE]\n"),
        (vec![error, stop.clone()], ""),
    ] {
        assert_eq!(end(run(tail, after).1), json!("Uncertain"));
    }
}

#[test]
fn a_stream_that_never_ends_is_given_up() {
    for provider in [Provider::Anthropic, Provider::OpenRouter] {
        let mut c = Completion::new(provider);
        let line = [b':'; 64 * 1024];
        let chunks = std::iter::from_fn(|| (!c.ended()).then(|| c.push(&line))).take(100);
        assert_eq!(chunks.count(), 5, "256 KiB without the end of a line");
        assert_eq!(end(c.finish()), json!("Uncertain"));

        let mut c = Completion::new(provider);
        let mut line = line;
        line[line.len() - 1] = b'\n';
        let chunks = std::iter::from_fn(|| (!c.ended()).then(|| c.push(&line))).take(1000);
        assert_eq!(chunks.count(), 513, "32 MiB of short lines");
        assert_eq!(end(c.finish()), json!("Uncertain"));
    }
}

#[test]
fn the_longest_answer_is_whole_as_json_and_as_a_stream() {
    for (size, whole) in [(TEXT_LIMIT, true), (TEXT_LIMIT + 1, false)] {
        let text = "x".repeat(size);
        let reply = json!({"stop_reason":"end_turn","content":[{"type":"text","text":text}],"usage":{"output_tokens":16384}});
        let mut c = Completion::new(Provider::Anthropic);
        for event in [
            json!({"type":"content_block_delta","delta":{"type":"text_delta","text":text}}),
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}}),
            json!({"type":"message_stop"}),
        ] {
            c.push(format!("data: {event}\n").as_bytes());
        }
        for reply in [
            Provider::Anthropic.reply("m", 200, reply.to_string().as_bytes()),
            c.finish(),
        ] {
            let mut run = routed("anthropic");
            run.apply(Command::Model { reply }).unwrap();
            assert_eq!(matches!(run.status, Status::Completed(_)), whole, "{size}");
        }
    }
}

#[test]
fn openrouter_stream() {
    let first =
        json!({"model":"up/m","choices":[{"delta":{"content":"hi"},"finish_reason":"stop"}]});
    let run = |late: &Value, tail: &str| {
        let mut c = Completion::new(Provider::OpenRouter);
        c.push(
            format!(": OPENROUTER PROCESSING\n\ndata: {first}\n\ndata: {late}\n\n{tail}")
                .as_bytes(),
        );
        c.finish()
    };
    let late = json!({"choices":[],"usage":{"total_tokens":3}});
    let repeated = json!({"choices":[{"delta":{"content":""},"finish_reason":"stop"}],"usage":{"total_tokens":3}});
    for late in [&late, &repeated] {
        for after in [
            "data: [DONE]\n\n",
            "data: [DONE]",
            "data: [DONE]\n\ndata: {\"error\":1}\n",
        ] {
            let reply = run(late, after);
            assert_eq!(reply.usage.total_tokens, Some(3));
            assert!(matches!(reply.end, End::Answered(m) if m["content"] == "hi"));
        }
        // The marker of the other provider ends nothing.
        for after in ["", "data: {\"type\":\"message_stop\",\"choices\":[]}\n"] {
            assert_eq!(end(run(late, after)), json!("Uncertain"));
        }
    }
    let filtered = json!({"choices":[{"delta":{},"finish_reason":"content_filter"}],"usage":{"total_tokens":3}});
    let reply = run(&filtered, "data: [DONE]\n");
    assert_eq!(reply.usage.total_tokens, Some(3));
    assert_eq!(end(reply), rejected("The model declined the request"));
    for error in [
        json!({"error":{"code":502},"choices":[{"delta":{"content":""},"finish_reason":"error"}]}),
        json!({"choices":[{"delta":{"content":""},"finish_reason":"error"}]}),
        json!({"choices":[{"delta":{},"error":{"code":502}}]}),
    ] {
        assert_eq!(end(run(&error, "data: [DONE]\n")), json!("Uncertain"));
    }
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
    let reply = json!({"choices":[{"finish_reason":"tool_calls","message":{"tool_calls":call}}]});
    run.apply(read(Provider::OpenRouter, "m", &reply)).unwrap();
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
