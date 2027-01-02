use orbit_types::{InvalidId, RequestId, Space};

fn request_id(text: &str) -> Result<RequestId, InvalidId> {
    text.to_owned().try_into()
}

#[test]
fn a_request_id_is_32_lowercase_hexadecimal_digits() {
    let text = "0123456789abcdef0123456789abcdef";
    assert_eq!(request_id(text).unwrap().as_str(), text);
    for wrong in [
        "",
        "0123456789abcdef0123456789abcde",
        "0123456789abcdef0123456789abcdef0",
        "0123456789abcdef0123456789abcdeF",
        "0123456789abcdef0123456789abcdeg",
    ] {
        assert_eq!(request_id(wrong), Err(InvalidId), "{wrong}");
    }
    assert_eq!(InvalidId.to_string(), "invalid id");
}

#[test]
fn a_space_is_personal_or_a_team() {
    for text in ["personal", "team:t1"] {
        let space = Space::try_from(text.to_owned()).unwrap();
        assert_eq!(String::from(space), text);
    }
    for wrong in ["", "team:", "t1", "Personal"] {
        let space = Space::try_from(wrong.to_owned());
        assert_eq!(space, Err(InvalidId), "{wrong}");
    }
}
