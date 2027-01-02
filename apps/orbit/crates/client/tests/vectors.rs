//! Runs the cases in `apps/orbit/tests/vectors`. The README there describes the format.

use orbit_client::{Client, Env, Event, command_url, read_reply, reduce};
use orbit_rules::{
    feature,
    goal::{self, GoalError},
    limit, merge, search, time,
};
use orbit_types::{Action, Document, EventDraft, Limits, RequestId, Resolution, Space};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

type Outcome<T> = Result<T, String>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    define: Map<String, Value>,
    cases: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pure {
    name: String,
    #[serde(default, rename = "rows")]
    _rows: Vec<String>,
    call: String,
    input: Value,
    output: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Steps {
    name: String,
    #[serde(default, rename = "rows")]
    _rows: Vec<String>,
    from: Option<String>,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    at: i64,
    event: Value,
    effects: Vec<Value>,
    #[serde(default)]
    state: Map<String, Value>,
    #[serde(default)]
    reads: Vec<Read>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    call: String,
    at: Option<i64>,
    space: Option<Space>,
    query: Option<String>,
    output: Value,
}

fn run(files: &[(String, String)]) -> Outcome<usize> {
    let mut count = 0;
    let mut failures = Vec::new();
    for (file, text) in files {
        match run_file(text) {
            Ok(cases) => count += cases,
            Err(error) => failures.push(format!("{file}: {error}")),
        }
    }
    if !failures.is_empty() {
        return Err(failures.join("\n\n"));
    }
    if count == 0 {
        return Err("no cases".into());
    }
    Ok(count)
}

fn run_file(text: &str) -> Outcome<usize> {
    let File { define, cases } = parse(text)?;
    if cases.is_empty() {
        return Err("no cases".into());
    }
    let count = cases.len();
    let mut names = BTreeSet::new();
    let mut ends = BTreeMap::new();
    let mut failures = Vec::new();
    for case in cases {
        let label = case["name"].to_string();
        let result = expand(case, &define).and_then(|case| run_case(case, &mut ends));
        match result {
            Ok(name) if names.insert(name.clone()) => {}
            Ok(_) => failures.push(format!("{label}: the name is used twice")),
            Err(error) => failures.push(format!("{label}: {error}")),
        }
    }
    if failures.is_empty() {
        Ok(count)
    } else {
        Err(failures.join("\n\n"))
    }
}

fn run_case(case: Value, ends: &mut BTreeMap<String, Client>) -> Outcome<String> {
    if case.get("call").is_some() {
        let case: Pure = read(case)?;
        let actual = call(&case.call, case.input)?;
        if actual != case.output {
            return Err(format!("expected {}\n  actual {actual}", case.output));
        }
        return Ok(case.name);
    }
    let case: Steps = read(case)?;
    if case.steps.is_empty() {
        return Err("no steps".into());
    }
    let mut client = match &case.from {
        Some(from) => ends
            .get(from)
            .cloned()
            .ok_or_else(|| format!("no earlier case {from}"))?,
        None => Client::default(),
    };
    for (index, step) in case.steps.into_iter().enumerate() {
        client = run_step(client, step).map_err(|error| format!("step {index}: {error}"))?;
    }
    ends.insert(case.name.clone(), client);
    Ok(case.name)
}

fn run_step(client: Client, step: Step) -> Outcome<Client> {
    let event: Event = read(step.event)?;
    let id: RequestId = read(json!(format!("{:032}", step.at)))?;
    let (client, effects) = reduce(client, event, &Env { now: step.at, id });
    compare(&Value::Array(step.effects), &write(&effects)?, "effects")?;
    let state = write(&client)?;
    compare(&Value::Object(step.state), &state, "state")?;
    for expected in step.reads {
        let output = look(&client, &expected, step.at)?;
        compare(&expected.output, &output, &expected.call)?;
    }
    // Platforms may keep the state as JSON, so nothing may get lost in it.
    let restored: Client = parse(&state.to_string())?;
    if restored != client {
        return Err("the state changes when it is written and read".into());
    }
    Ok(restored)
}

fn look(client: &Client, read: &Read, at: i64) -> Outcome<Value> {
    let now = read.at.unwrap_or(at);
    let replica = || {
        let space = read.space.as_ref().ok_or("space is missing")?;
        Ok::<_, String>(client.replica(space))
    };
    match read.call.as_str() {
        "teams" => write(&client.teams(now)),
        "next_deadline" => write(&client.next_deadline()),
        "draft" => write(&replica()?.and_then(|r| r.draft(now))),
        "readable" => write(&replica()?.is_some_and(|r| r.readable(now).is_some())),
        "answer_deadline" => write(&replica()?.and_then(|r| r.answer_deadline(now))),
        "search" => {
            let query = read.query.as_deref().ok_or("query is missing")?;
            let found = replica()?.and_then(|replica| replica.search(query, now));
            Ok(found.map_or(Value::Null, |found| {
                let ids: Vec<_> = found.documents.iter().map(|d| d.id.as_str()).collect();
                json!({ "documents": ids, "partial": found.partial, "until": found.until })
            }))
        }
        call => Err(format!("unknown read {call}")),
    }
}

fn call(name: &str, input: Value) -> Outcome<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Drafts {
        base: String,
        mine: String,
        theirs: String,
        resolution: Option<Resolution>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Answer {
        action: Action,
        status: u16,
        body: String,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Layers {
        space: Space,
        layers: Vec<feature::Switches>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Time {
        text: String,
        zone: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Goal {
        title: String,
        query: String,
        #[serde(default)]
        events: Vec<EventDraft>,
        max_events: usize,
        #[serde(default)]
        targets: BTreeMap<String, String>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Search {
        query: String,
        documents: Vec<Document>,
    }

    match name {
        "merge" => {
            let Drafts {
                base, mine, theirs, ..
            } = read(input)?;
            result(merge::merge(&base, &mine, &theirs))
        }
        "resolve" => {
            let drafts: Drafts = read(input)?;
            let resolution = drafts.resolution.ok_or("resolution is missing")?;
            let conflict = match merge::merge(&drafts.base, &drafts.mine, &drafts.theirs) {
                Ok(merge::Merge::Conflicted(conflict)) => Some(conflict),
                _ => None,
            };
            result(merge::resolve(
                conflict.as_ref(),
                &drafts.mine,
                &drafts.theirs,
                &resolution,
            ))
        }
        "command_url" => {
            let address: String = read(input)?;
            result(command_url(&address).map_err(|_| "invalid"))
        }
        "read_reply" => {
            let Answer {
                action,
                status,
                body,
            } = read(input)?;
            write(&read_reply(&action, status, &body))
        }
        // The whole event, because a platform passes events as JSON.
        "read_event" => {
            let text: String = read(input)?;
            let event = serde_json::from_str::<Event>(&text);
            result(event.map_err(|_| "invalid"))
        }
        "limits" => {
            let settings: Map<String, Value> = read(input)?;
            result(limit::from_settings(&settings).map_err(|error| error.0))
        }
        "events_per_goal" => {
            let limits: Limits = read(input)?;
            write(&limit::events_per_goal(&limits))
        }
        "features" => {
            let Layers { space, layers } = read(input)?;
            write(&feature::enabled(&space, &layers))
        }
        "allows_offline_search" => write(&feature::allows_offline_search(&read(input)?)),
        "timestamp" => {
            let Time { text, zone } = read(input)?;
            result(time::timestamp(&text, zone.as_deref()))
        }
        "check_goal" => {
            let goal: Goal = read(input)?;
            let checked: Result<(), GoalError> = goal::check(
                &goal.title,
                &goal.query,
                &goal.events,
                goal.max_events,
                &goal.targets,
            );
            result(checked)
        }
        "terms" => {
            let query: String = read(input)?;
            write(&search::terms(&query))
        }
        "rank" => {
            let Search { query, documents } = read(input)?;
            let ranked = search::rank(&query, documents.iter());
            write(&ranked.iter().map(|d| &d.id).collect::<Vec<_>>())
        }
        name => Err(format!("unknown call {name}")),
    }
}

fn result<T: Serialize, E: Serialize>(result: Result<T, E>) -> Outcome<Value> {
    Ok(match result {
        Ok(value) => json!({ "ok": write(&value)? }),
        Err(error) => json!({ "error": write(&error)? }),
    })
}

/// Replaces `{"$text": [[part, count], ...]}` and `{"$use": name, ...changes}`.
fn expand(value: Value, define: &Map<String, Value>) -> Outcome<Value> {
    match value {
        Value::Array(items) => items.into_iter().map(|item| expand(item, define)).collect(),
        Value::Object(mut fields) => {
            if let Some(repeat) = fields.remove("$text") {
                let parts: Vec<(String, usize)> = read(repeat)?;
                let text = parts.iter().map(|(part, count)| part.repeat(*count));
                return Ok(Value::String(text.collect()));
            }
            let base = match fields.remove("$use") {
                Some(name) => {
                    let name: String = read(name)?;
                    let base = define.get(&name).ok_or(format!("{name} is not defined"))?;
                    Some(expand(base.clone(), define)?)
                }
                None => None,
            };
            let mut changes = Map::new();
            for (key, value) in fields {
                changes.insert(key, expand(value, define)?);
            }
            Ok(match base {
                Some(base) => overlay(base, Value::Object(changes)),
                None => Value::Object(changes),
            })
        }
        value => Ok(value),
    }
}

fn overlay(base: Value, changes: Value) -> Value {
    match (base, changes) {
        (Value::Object(mut base), Value::Object(changes)) => {
            for (key, change) in changes {
                let old = base.remove(&key).unwrap_or_default();
                base.insert(key, overlay(old, change));
            }
            Value::Object(base)
        }
        (_, changes) => changes,
    }
}

/// An expected object names the fields that matter, or all of them with `"$only": true`.
fn compare(expected: &Value, actual: &Value, path: &str) -> Outcome<()> {
    match (expected, actual) {
        (Value::Object(expected), Value::Object(actual)) => {
            if expected.contains_key("$only")
                && let Some(extra) = actual.keys().find(|key| !expected.contains_key(*key))
            {
                return Err(format!("{path}.{extra} is not expected"));
            }
            expected
                .iter()
                .filter(|(key, _)| *key != "$only")
                .try_for_each(|(key, value)| {
                    let actual = actual.get(key).unwrap_or(&Value::Null);
                    compare(value, actual, &format!("{path}.{key}"))
                })
        }
        (Value::Array(expected), Value::Array(actual)) if expected.len() == actual.len() => {
            expected
                .iter()
                .zip(actual)
                .enumerate()
                .try_for_each(|(index, (e, a))| compare(e, a, &format!("{path}[{index}]")))
        }
        _ if expected == actual => Ok(()),
        _ => Err(format!("{path}\n  expected {expected}\n  actual {actual}")),
    }
}

fn read<T: DeserializeOwned>(value: Value) -> Outcome<T> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}

fn write<T: Serialize>(value: &T) -> Outcome<Value> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

fn parse<T: DeserializeOwned>(text: &str) -> Outcome<T> {
    serde_json::from_str(text).map_err(|error| error.to_string())
}

#[test]
fn every_vector_holds() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/vectors");
    let mut files: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "json"))
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, fs::read_to_string(path).unwrap())
        })
        .collect();
    files.sort();
    match run(&files) {
        Ok(count) => println!("{count} cases in {} files", files.len()),
        Err(error) => panic!("{error}"),
    }
}

#[test]
fn a_run_that_checks_nothing_fails() {
    assert!(run(&[]).is_err());
    let run = |text: &str| run(&[("case.json".into(), text.into())]);
    assert!(run(r#"{"cases":[]}"#).is_err());
    assert!(run(r#"{"cases":[{"name":"a","steps":[]}]}"#).is_err());
    assert!(run(r#"{"cases":[{"name":"a","call":"gone","input":1,"output":1}]}"#).is_err());

    let case = r#"{"name":"a","call":"terms","input":"가","output":["가"]}"#;
    assert_eq!(run(&format!(r#"{{"cases":[{case}]}}"#)), Ok(1));
    assert!(run(&format!(r#"{{"cases":[{case},{case}]}}"#)).is_err());
}

#[test]
fn a_wrong_expectation_fails() {
    let step = |effects: &str, state: &str| {
        let text = format!(
            r#"{{"cases":[{{"name":"a","steps":[{{"at":1,"event":{{"signed_in":{{"person":"p1"}}}},"effects":{effects},"state":{state}}}]}}]}}"#
        );
        run(&[("case.json".into(), text)])
    };
    assert_eq!(step("[]", r#"{"account":{"person":"p1"}}"#), Ok(1));
    assert!(step("[]", r#"{"account":{"person":"p2"}}"#).is_err());
    assert!(step("[]", r#"{"account":null}"#).is_err());
    assert!(step("[]", r#"{"$only":true,"account":{}}"#).is_err());
    assert!(step(r#"["sign_in_required"]"#, "{}").is_err());
}
