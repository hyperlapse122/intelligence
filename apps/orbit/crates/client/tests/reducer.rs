//! What holds for every order of events. The single cases are in `apps/orbit/tests/vectors`.

use orbit_client::{Client, Effect, Env, Event, Held, Replica, reduce};
use proptest::{collection::vec, prelude::*, sample::select};
use serde_json::{Value, json};

const SPACES: [&str; 2] = ["personal", "team:t1"];
const HEADS: [(&str, &str); 3] = [
    ("d1", "가\n나\n다"),
    ("d2", "가\n나\n다?"),
    ("d3", "가!\n나\n다"),
];

/// An event for the epoch and the request that the client has at that moment.
#[derive(Debug, Clone)]
enum Do {
    Event(Value),
    Reply(&'static str, Value),
    Unseal(&'static str),
}

fn delta() -> impl Strategy<Value = Value> {
    let features = select(vec![
        json!(["ask", "goals", "graph", "index", "read", "resolve"]),
        json!(["goals", "read"]),
        json!(["read"]),
    ]);
    let person = prop_oneof![9 => Just("p1"), 1 => Just("p2")];
    let teams = prop_oneof![9 => Just(json!(["t1"])), 1 => Just(json!([]))];
    let period = select(vec![0, 5, 60]);
    (
        person,
        teams,
        features,
        period,
        select(&HEADS[..]),
        any::<(bool, bool)>(),
    )
        .prop_map(
            |(person, teams, features, period, (revision, text), (reset, more))| {
                json!({"delta": {
                    "cursor": "c", "reset": reset, "more": more, "person": person, "teams": teams,
                    "features": features, "evidence": revision,
                    "limits": {"events": 21, "budget": 24, "offline_seconds": period},
                    "draft": {"revision": revision, "text": text},
                }})
            },
        )
}

/// `accepted` stands for the answer that fits the open request.
fn reply() -> impl Strategy<Value = Value> {
    let failures = vec![
        json!("lost"),
        json!("unreadable"),
        json!({"refused": "sign_in_required"}),
        json!({"refused": "denied"}),
        json!({"refused": "conflict"}),
        json!({"refused": "invalid"}),
        json!({"refused": "unavailable"}),
    ];
    prop_oneof![
        5 => delta(),
        5 => Just(json!("accepted")),
        1 => any::<bool>().prop_map(|reset| json!({"index_delta": {"cursor": "i", "reset": reset}})),
        2 => select(failures).prop_map(|failure| json!({ "failed": failure })),
    ]
}

fn step() -> impl Strategy<Value = Do> {
    let space = || select(&SPACES[..]);
    let text = select(vec!["가\n나\n다", "가!\n나\n다", "내 것\n나\n다", "글"]);
    let picks = select(vec![
        json!("mine"),
        json!("theirs"),
        json!({"picks": ["mine"]}),
    ]);
    prop_oneof![
        1 => Just(Do::Event(json!({"signed_in": {"person": "p1"}}))),
        1 => Just(Do::Event(json!("connection_lost"))),
        1 => Just(Do::Event(json!("tick"))),
        6 => space().prop_map(|s| Do::Event(json!({"sync": {"space": s}}))),
        12 => (space(), reply()).prop_map(|(s, reply)| Do::Reply(s, reply)),
        3 => space().prop_map(Do::Unseal),
        3 => (space(), text).prop_map(|(s, t)| Do::Event(json!({"edit_draft": {"space": s, "text": t}}))),
        1 => (space(), select(&HEADS[..]), picks).prop_map(|(s, (head, _), r)| {
            Do::Event(json!({"resolve_draft": {"space": s, "head": head, "resolution": r}}))
        }),
        2 => space().prop_map(|s| Do::Event(json!({"queue_goal": {"space": s, "title": "가", "query": "나"}}))),
    ]
}

fn replica<'a>(client: &'a Client, space: &str) -> Option<&'a Replica> {
    client.replica(&serde_json::from_value(json!(space)).unwrap())
}

fn event(client: &Client, step: Do) -> Event {
    let value = match step {
        Do::Event(event) => event,
        Do::Reply(space, mut reply) => {
            let replica = replica(client, space);
            let call = replica.and_then(|r| r.round.as_ref()?.call.as_ref());
            if reply == "accepted" {
                let call = serde_json::to_value(call).unwrap();
                reply = match call.get("submit_goal") {
                    Some(id) => json!({"submitted": {"id": id}}),
                    None => json!({"saved": {"revision": "d3", "text": "가!\n나\n다"}}),
                };
            }
            json!({"reply": {"space": space, "epoch": replica.map_or(0, |r| r.epoch), "reply": reply}})
        }
        Do::Unseal(space) => {
            let replica = replica(client, space);
            let edits = replica.map_or(0, |r| r.unsent.edits());
            let goal = |n| json!({"request_id": format!("{n:032}"), "title": "가", "query": "나", "refused": null});
            let unsent = json!({"draft": null, "goals": (0..edits).map(goal).collect::<Vec<_>>()});
            let epoch = replica.map_or(0, |r| r.epoch);
            json!({"unsealed": {"space": space, "epoch": epoch, "unsent": unsent}})
        }
    };
    serde_json::from_value(value).unwrap()
}

fn replicas(client: &Client) -> impl Iterator<Item = &Replica> {
    client
        .account
        .iter()
        .flat_map(|account| account.spaces.values())
}

fn edits(client: &Client) -> usize {
    replicas(client).map(|replica| replica.unsent.edits()).sum()
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 300,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn the_client_stays_consistent(steps in vec((step(), 0..4_000i64), 1..80)) {
        let mut client = Client::default();
        let mut now = 100_000;
        for (index, (step, pause)) in steps.into_iter().enumerate() {
            now += pause;
            let event = event(&client, step);
            // These can settle an edit: the server has it, or it equals the server's draft.
            let may_settle = matches!(
                event,
                Event::Reply { .. } | Event::EditDraft { .. } | Event::ResolveDraft { .. } | Event::Unsealed { .. }
            );
            let id = serde_json::from_value(json!(format!("{:032}", index + 1_000))).unwrap();
            let before = edits(&client);
            let (next, effects) = reduce(client, event, &Env { now, id });
            client = next;

            let lost: usize = effects.iter().map(|effect| match effect {
                Effect::Erase { lost_edits, .. } => *lost_edits,
                _ => 0,
            }).sum();
            prop_assert!(may_settle || edits(&client) + lost >= before, "edits vanished: {effects:?}");

            for replica in replicas(&client) {
                let waits = replica.round.as_ref().is_none_or(|round| round.call.is_some());
                prop_assert!(waits, "a round waits for nothing: {replica:?}");
                let is_readable = replica.readable(now).is_some();
                prop_assert!(is_readable || replica.answer.is_none(), "an answer outlived its rows");
                let is_open = matches!(&replica.unsent, Held::Open(unsent) if unsent.edits() > 0);
                prop_assert!(is_readable || replica.online || !is_open, "edits are open without rows");
                if let Some(rows) = &replica.rows {
                    prop_assert!(rows.period() == 0 || now < rows.deadline());
                }
            }
            for effect in &effects {
                if let Effect::Send { epoch, command } = effect {
                    let current = client.replica(&command.space).map(|replica| replica.epoch);
                    prop_assert_eq!(current, Some(*epoch));
                }
            }
            let text = serde_json::to_string(&client).unwrap();
            prop_assert_eq!(&serde_json::from_str::<Client>(&text).unwrap(), &client);
        }
    }
}
