use intelligence_core::space::revision;

#[test]
fn revision_is_one_quoted_unsigned_decimal() {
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
