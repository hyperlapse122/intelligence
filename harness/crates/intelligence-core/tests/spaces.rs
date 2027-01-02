use intelligence_core::space::{Directory, valid_id};

#[test]
fn credentials_bind_one_space() {
    let token = "a".repeat(32);
    let other = "b".repeat(32);
    for input in [
        format!(r#"{{"one":"{token}","two":"{token}"}}"#),
        format!(r#"{{"one":"{token}","one":"{other}"}}"#),
        format!(r#"{{"../two":"{token}"}}"#),
        r#"{"one":"short"}"#.into(),
    ] {
        assert!(serde_json::from_str::<Directory>(&input).is_err());
    }
    let directory: Directory =
        serde_json::from_str(&format!(r#"{{"one":"{token}","two":"{other}"}}"#)).unwrap();
    assert_eq!(
        directory
            .authenticate(&format!("Bearer {token}"))
            .unwrap()
            .id(),
        "one"
    );
    assert!(directory.authenticate(&token).is_none());
    assert!(
        directory
            .authenticate(&format!("Bearer {token}b"))
            .is_none()
    );
    for id in ["", ".", "..", "a/b", "a%2Fb", "a\\b", "你好"] {
        assert!(!valid_id(id));
    }
}

#[test]
fn owner_assertions_cannot_select_a_different_space() {
    use intelligence_core::space::AccessError;
    let token = "a".repeat(32);
    let directory: Directory =
        serde_json::from_value(serde_json::json!({"one":token,"two":"b".repeat(32)})).unwrap();
    let auth = format!("Bearer {token}");
    assert_eq!(
        directory.authorize(&auth, Some(b"one")).unwrap().id(),
        "one"
    );
    assert_eq!(
        directory.authorize(&auth, Some(b"two")),
        Err(AccessError::Mismatch)
    );
    assert_eq!(
        directory.authorize("", Some(b"two")),
        Err(AccessError::Unauthorized)
    );
}
#[test]
fn revision_is_one_quoted_unsigned_decimal() {
    use intelligence_core::space::revision;
    for invalid in [
        "1",
        "\"+1\"",
        "\"-1\"",
        "W/\"1\"",
        "\"1\",\"2\"",
        "*",
        "\"\"",
    ] {
        assert_eq!(revision::<i64>(invalid), None);
        assert_eq!(revision::<u32>(invalid), None);
    }
    assert_eq!(revision::<u32>("\"4294967296\""), None);
    assert_eq!(revision::<i64>("\"4294967296\""), Some(4294967296));
}
