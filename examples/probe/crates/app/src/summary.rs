//! A summary by a text-only run of the harness.
use crate::{
    note::{self, Stored, Summary},
    refusal::Refusal,
};
use harness_client::{Action, Client, Error, Http, StatusCode};
use platform_identity::Access;
use platform_vault::Entropy;
use probe_notes::Note;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summarize {
    /// Names the run too, so the same request never pays for two answers.
    pub request: String,
    pub version: u32,
}

fn goal(text: &str) -> String {
    format!("다음 메모를 해요체 한두 문장으로 요약하세요.\n\n{text}")
}
fn refused<E>(error: Error<E>) -> Refusal {
    match error {
        // Another request is working on this run.
        Error::Status(StatusCode::CONFLICT | StatusCode::PRECONDITION_FAILED) => Refusal::Busy,
        // An earlier attempt failed and removed the run.
        Error::Status(StatusCode::GONE | StatusCode::NOT_FOUND) => Refusal::NoSummary,
        // The id was used for another text.
        Error::Terms => Refusal::Changed,
        Error::Transport(_) => Refusal::Unavailable("no answer from the harness"),
        Error::Status(_) => Refusal::Unavailable("the harness refused"),
        Error::Invalid | Error::Protocol => Refusal::Unavailable("the harness client"),
    }
}

pub async fn summarize<H: Http>(
    access: &Access<'_>,
    entropy: &dyn Entropy,
    runs: &Client<H>,
    ask: Summarize,
) -> Result<Note, Refusal> {
    if !probe_notes::valid_request(&ask.request) {
        return Err(Refusal::Note(probe_notes::NoteError::Format));
    }
    let id = ask.request.as_str();
    let (version, stored) = note::load(access).await?;
    if stored.summary.is_some_and(|s| s.request == id) {
        return note::read(access).await;
    }
    if version != ask.version || version == 0 {
        return Err(Refusal::Changed);
    }
    let mut view = runs
        .create_or_resume(id, &goal(&stored.text))
        .await
        .map_err(refused)?;
    let (at, answer) = loop {
        let at = view["version"].as_u64().unwrap_or_default();
        let status = &view["run"]["status"];
        if status == "Ready" {
            let step = runs.act(id, Action::Step, at, "").await;
            view = step.map_err(refused)?;
        } else if status == "Running" {
            return Err(Refusal::Busy);
        } else {
            break (at, status["Completed"].as_str());
        }
    };
    if let Some(answer) = answer {
        let text = answer.trim().into();
        let note = Stored {
            text: stored.text,
            summary: Some(Summary {
                request: id.into(),
                text,
            }),
        };
        let request = (id, "note.summary");
        note::store(access, entropy, request, version, &note).await?;
    }
    // The harness removes a run that stays behind after a day.
    _ = runs.delete(id, at).await;
    if answer.is_none() {
        return Err(Refusal::NoSummary);
    }
    note::read(access).await
}
