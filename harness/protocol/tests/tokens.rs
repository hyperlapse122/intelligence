use harness_protocol::{Call, Claims, SigningKey, Token, public_key, sign};

const NOW: u64 = 1_800_000_000;
const CALL: Call = Call {
    method: "POST",
    path: "/runs/one/step",
    version: Some(3),
    body: b"text",
};

fn key() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

fn claims() -> Claims {
    Claims {
        app: "notes".into(),
        environment: "test".into(),
        space: "alice".into(),
        routes: ["default".into()].into(),
        method: "POST".into(),
        path: "/runs/one/step".into(),
        body_sha256: CALL.body_sha256(),
        version: Some(3),
        request: "r1".into(),
        issued: NOW,
        expires: NOW + 300,
    }
}

fn accepted_by(key: &SigningKey, token: &str, now: u64, call: &Call<'_>) -> bool {
    let header = format!("Bearer {token}");
    Token::parse(&header)
        .and_then(|token| token.verify(&key.verifying_key(), "test", now, call))
        .is_some()
}

fn accepted(claims: &Claims, now: u64, call: &Call<'_>) -> bool {
    accepted_by(&key(), &sign(&key(), "k1", claims), now, call)
}

#[test]
fn a_token_fits_one_request_only() {
    assert!(accepted(&claims(), NOW, &CALL));
    for other in [
        Call {
            method: "GET",
            ..CALL
        },
        Call {
            path: "/runs/two/step",
            ..CALL
        },
        Call {
            path: "/runs/one/step?x=1",
            ..CALL
        },
        Call {
            version: Some(4),
            ..CALL
        },
        Call {
            version: None,
            ..CALL
        },
        Call {
            body: b"other",
            ..CALL
        },
    ] {
        assert!(!accepted(&claims(), NOW, &other), "{other:?}");
    }
    let elsewhere = Claims {
        environment: "production".into(),
        ..claims()
    };
    assert!(!accepted(&elsewhere, NOW, &CALL));
}

#[test]
fn a_token_works_for_a_short_time_only() {
    assert!(accepted(&claims(), NOW + 299, &CALL));
    assert!(!accepted(&claims(), NOW + 300, &CALL));
    assert!(accepted(&claims(), NOW - 30, &CALL));
    assert!(!accepted(&claims(), NOW - 31, &CALL));
    for expires in [NOW + 301, NOW, NOW - 1, u64::MAX] {
        assert!(
            !accepted(
                &Claims {
                    expires,
                    ..claims()
                },
                NOW - 10,
                &CALL
            ),
            "{expires}"
        );
    }
}

#[test]
fn only_the_holder_of_the_key_can_make_or_change_a_token() {
    let token = sign(&key(), "k1", &claims());
    assert!(!accepted_by(
        &SigningKey::from_bytes(&[8; 32]),
        &token,
        NOW,
        &CALL
    ));
    let (signed, signature) = token.rsplit_once('.').unwrap();
    let other = sign(
        &key(),
        "k1",
        &Claims {
            space: "bob".into(),
            ..claims()
        },
    );
    let (other, _) = other.rsplit_once('.').unwrap();
    for changed in [
        format!("{other}.{signature}"),
        token.replace(".k1.", ".k2."),
        format!("{signed}."),
        format!("{token}="),
        signed.to_owned(),
        String::new(),
    ] {
        assert!(!accepted_by(&key(), &changed, NOW, &CALL), "{changed}");
    }
}

#[test]
fn names_that_could_reach_another_space_are_refused() {
    for (app, space) in [("notes_a", "b"), ("notes", ""), ("notes", "../x")] {
        let claims = Claims {
            app: app.into(),
            space: space.into(),
            ..claims()
        };
        assert!(!accepted(&claims, NOW, &CALL), "{app} {space}");
    }
}

#[test]
fn weak_or_malformed_public_keys_are_refused() {
    use base64ct::{Base64UrlUnpadded, Encoding};
    let valid = Base64UrlUnpadded::encode_string(key().verifying_key().as_bytes());
    assert!(public_key(&valid).is_some());
    let mut identity = [0; 32];
    identity[0] = 1;
    for bad in [
        Base64UrlUnpadded::encode_string(&identity),
        Base64UrlUnpadded::encode_string(&[7; 31]),
        format!("{valid}="),
        String::new(),
    ] {
        assert!(public_key(&bad).is_none(), "{bad}");
    }
}
