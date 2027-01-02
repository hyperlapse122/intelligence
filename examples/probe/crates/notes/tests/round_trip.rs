use probe_notes::{LONGEST, NoteError, Save, read_note, read_save, write_save};
use serde_json::Value;

fn save(text: &str) -> Save {
    Save {
        request: "r-1".into(),
        text: text.into(),
        version: 2,
    }
}

/// Swift, Kotlin and WebAssembly run the same file.
#[test]
fn a_note_survives_the_round_trip() {
    let case: Value = serde_json::from_str(include_str!("../../../tests/round-trip.json")).unwrap();
    let text = |name: &str| case[name].as_str().unwrap();
    let sent: Save = serde_json::from_value(case["save"].clone()).unwrap();
    let body = write_save(sent.clone()).unwrap();
    assert_eq!(body, text("body"));
    assert_eq!(read_save(&body), Ok(sent.clone()));
    let note = read_note(text("answer")).unwrap();
    assert_eq!((note.text, note.version), (sent.text, 3));
    assert_eq!(note.summary.as_deref(), Some(text("summary")));
    assert_eq!(write_save(save(text("blank"))), Err(NoteError::Empty));
}

#[test]
fn both_sides_refuse_the_same_notes() {
    let longest = "가".repeat(LONGEST);
    assert!(write_save(save(&longest)).is_ok());
    let wrong = [
        (save(&format!("{longest}가")), NoteError::TooLong),
        (
            Save {
                request: "../r".into(),
                ..save("a")
            },
            NoteError::Format,
        ),
    ];
    for (save, error) in wrong {
        let body = serde_json::to_string(&save).unwrap();
        assert_eq!(write_save(save), Err(error));
        assert_eq!(read_save(&body), Err(error));
    }
    for body in ["", "{}", r#"{"request":"r","text":"a","version":-1}"#] {
        assert_eq!(read_save(body), Err(NoteError::Format));
    }
}
