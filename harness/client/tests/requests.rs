use ed25519_dalek::SigningKey;
use harness_client::{Client, Error, Http, Signer};
use harness_protocol::{Action, Call, Claims, Token};
use http::{Request, Response, StatusCode};
use std::{
    cell::RefCell,
    time::{SystemTime, UNIX_EPOCH},
};

/// A harness with prepared answers. It checks every token and keeps the claims.
struct Harness {
    answers: RefCell<Vec<Option<(u16, &'static str)>>>,
    seen: RefCell<Vec<Claims>>,
    keys: RefCell<Vec<String>>,
}

impl Http for &Harness {
    type Error = &'static str;
    async fn send(&self, request: Request<Vec<u8>>) -> Result<Response<Vec<u8>>, Self::Error> {
        let header = |name| {
            let value = request.headers().get(name)?;
            Some(value.to_str().unwrap().to_owned())
        };
        let version: Option<String> = header("if-match");
        let call = Call {
            method: request.method().as_str(),
            path: request.uri().path_and_query().unwrap().as_str(),
            version: version.map(|v| v.trim_matches('"').parse().unwrap()),
            body: request.body(),
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let key = SigningKey::from_bytes(&[0; 32]).verifying_key();
        let authorization = header("authorization").unwrap();
        let token = Token::parse(&authorization).unwrap();
        assert_eq!(token.signer(), ("notes", "k1"));
        let claims = token.verify(&key, "test", now.as_secs(), &call).unwrap();
        assert_eq!(header("x-intelligence-space").unwrap(), "notes_alice");
        self.seen.borrow_mut().push(claims);
        self.keys
            .borrow_mut()
            .push(header("x-intelligence-seal").unwrap());
        let (status, body) = self
            .answers
            .borrow_mut()
            .remove(0)
            .ok_or("connection lost")?;
        let mut response = Response::new(body.as_bytes().to_vec());
        *response.status_mut() = StatusCode::from_u16(status).unwrap();
        Ok(response)
    }
}

fn harness(answers: &[Option<(u16, &'static str)>]) -> Harness {
    Harness {
        answers: RefCell::new(answers.to_vec()),
        seen: RefCell::default(),
        keys: RefCell::default(),
    }
}

fn signer() -> Signer {
    Signer::new("notes", "test", "k1", &"A".repeat(43), &"A".repeat(43)).unwrap()
}

fn client(harness: &Harness) -> Client<&Harness> {
    Client::new(
        harness,
        signer(),
        "https://harness.test",
        "alice",
        "default",
    )
    .unwrap()
}

const READY: &str = r#"{"version":0,"run":{"status":"Ready","messages":[{},{"content":"goal"}]}}"#;
const DONE: &str = r#"{"version":1,"run":{"status":{"Completed":"yes"}}}"#;

#[tokio::test]
async fn a_lost_reply_is_answered_by_a_status_request_with_a_new_token() {
    let harness = harness(&[Some((201, READY)), None, Some((200, DONE))]);
    let client = client(&harness);
    client.create_or_resume("one", "goal").await.unwrap();
    let lost = client.act("one", Action::Step, 0, "").await;
    assert!(matches!(lost, Err(Error::Transport(_))));
    let saved = client.read("one").await.unwrap();
    assert_eq!(saved["run"]["status"]["Completed"], "yes");
    let seen = harness.seen.borrow();
    assert_eq!(seen[1].version, Some(0));
    assert_eq!(seen[1].path, "/runs/one/step");
    assert_eq!(seen[2].method, "GET");
    assert_ne!(seen[1].request, seen[2].request);
}

#[tokio::test]
async fn an_existing_run_is_resumed_only_with_the_same_terms() {
    let harness = harness(&[
        Some((409, "{}")),
        Some((200, READY)),
        Some((409, "{}")),
        Some((200, READY)),
    ]);
    let client = client(&harness);
    assert!(client.create_or_resume("one", "goal").await.is_ok());
    let other = client.create_or_resume("one", "another goal").await;
    assert!(matches!(other, Err(Error::Terms)));
}

#[tokio::test]
async fn refusals_and_foreign_answers_are_errors() {
    let harness = harness(&[Some((403, "{}")), Some((200, "<html>")), Some((200, "{}"))]);
    let client = client(&harness);
    let refused = client.read("one").await;
    assert!(matches!(refused, Err(Error::Status(StatusCode::FORBIDDEN))));
    for _ in 0..2 {
        assert!(matches!(client.read("one").await, Err(Error::Protocol)));
    }
    assert!(matches!(client.read("../one").await, Err(Error::Invalid)));
    assert_eq!(harness.seen.borrow().len(), 3);
}

#[test]
fn tokens_are_sent_to_a_protected_origin_only() {
    let harness = harness(&[]);
    for (endpoint, valid) in [
        ("https://harness.test/", true),
        ("https://harness.test:8443", true),
        ("http://127.0.0.1:8080", true),
        ("http://[::1]:8080", true),
        ("http://harness.test", false),
        ("http://localhost.harness.test", false),
        ("https://user:secret@harness.test", false),
        ("https://harness.test/base", false),
        ("https://harness.test?x=1", false),
        ("https://harness.test#x", false),
        ("harness.test", false),
        ("", false),
    ] {
        let client = Client::new(&harness, signer(), endpoint, "alice", "default");
        assert_eq!(client.is_ok(), valid, "{endpoint}");
    }
}

#[test]
fn a_signer_needs_a_whole_key_and_valid_names() {
    let good = "A".repeat(43);
    assert!(Signer::new("notes", "test", "k1", &good, &good).is_some());
    for (app, environment, key_id, secret, seal) in [
        ("notes_a", "test", "k1", good.as_str(), good.as_str()),
        ("notes", "", "k1", &good, &good),
        ("notes", "test", "k.1", &good, &good),
        ("notes", "test", "k1", "AAAA", &good),
        ("notes", "test", "k1", &good, "AAAA"),
    ] {
        assert!(Signer::new(app, environment, key_id, secret, seal).is_none());
    }
}

#[tokio::test]
async fn each_run_has_its_own_key_that_a_new_signing_key_does_not_change() {
    let harness = harness(&[Some((200, DONE)); 3]);
    let seal = "A".repeat(43);
    let signer =
        |secret: &str, seal: &str| Signer::new("notes", "test", "k1", secret, seal).unwrap();
    let read = async |signer: Signer, id: &str| {
        Client::new(&harness, signer, "https://harness.test", "alice", "default")
            .unwrap()
            .read(id)
            .await
            .unwrap();
        harness.keys.borrow().last().unwrap().clone()
    };
    let first = read(signer(&seal, &seal), "one").await;
    assert_ne!(read(signer(&seal, &seal), "two").await, first);
    assert_ne!(
        read(signer(&seal, &format!("E{}", "A".repeat(42))), "one").await,
        first
    );
    // Another client of the same app must come to the same key.
    assert_eq!(first, "Nlie3AyI_7NCaErHjxShagUcUaUqQrrVPiRf8GzX-bY");
}

#[tokio::test]
async fn deleting_again_after_a_lost_reply_succeeds() {
    let harness = harness(&[None, Some((404, "{}")), Some((412, "{}"))]);
    let client = client(&harness);
    assert!(matches!(
        client.delete("one", 2).await,
        Err(Error::Transport(_))
    ));
    client.delete("one", 2).await.unwrap();
    let changed = client.delete("one", 2).await;
    assert!(matches!(
        changed,
        Err(Error::Status(StatusCode::PRECONDITION_FAILED))
    ));
    let seen = harness.seen.borrow();
    assert_eq!(
        (seen[0].method.as_str(), seen[0].version),
        ("DELETE", Some(2))
    );
}
