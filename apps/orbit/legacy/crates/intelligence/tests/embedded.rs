use intelligence::{Command, Effect, Error, Host, Status};
use serde_json::json;

fn tool(name: &str, args: serde_json::Value) -> Command {
    Command::Model {
        response: json!({"choices":[{"message":{"tool_calls":[{"id":"c","type":"function","function":{"name":name,"arguments":args.to_string()}}]}}],"usage":{"total_tokens":1}}),
    }
}

#[test]
fn storage_requires_approval_and_stays_private_after_restart() {
    let directory = json!({"alice":"a".repeat(32),"bob":"b".repeat(32)}).to_string();
    for kind in ["memory", "artifact"] {
        let mut host = Host::open(&directory, "{}").unwrap();
        let mut alice = host.connect(&format!("Bearer {}", "a".repeat(32))).unwrap();
        alice.schedule("s", "op", "save", 0).unwrap();
        alice.next("s", 0).unwrap();
        alice
            .apply(
                "s",
                "op",
                0,
                tool(
                    &format!("{kind}_put"),
                    json!({"key":"note","value":"orchid"}),
                ),
            )
            .unwrap();
        assert!(matches!(
            alice.get("s", "op").unwrap().run.status,
            Status::Approval
        ));
        assert_eq!(alice.storage_step("s", "op", 1), Err(Error::Conflict));
        alice.apply("s", "op", 1, Command::Approve).unwrap();
        alice.storage_step("s", "op", 2).unwrap();
        assert_eq!(alice.storage_step("s", "op", 2), Err(Error::Conflict));
        let mut restored = Host::open(&directory, &host.snapshot().unwrap()).unwrap();
        for (user, expected) in [("b", false), ("a", true)] {
            let mut space = restored
                .connect(&format!("Bearer {}", user.repeat(32)))
                .unwrap();
            space.schedule("read", "op", "read", 0).unwrap();
            space.next("read", 0).unwrap();
            space
                .apply(
                    "read",
                    "op",
                    0,
                    tool(&format!("{kind}_get"), json!({"key":"note"})),
                )
                .unwrap();
            space.storage_step("read", "op", 1).unwrap();
            let Some(Effect::Model { body }) = space.get("read", "op").unwrap().run.effect() else {
                panic!()
            };
            assert_eq!(body.to_string().contains("orchid"), expected);
        }
    }
}
