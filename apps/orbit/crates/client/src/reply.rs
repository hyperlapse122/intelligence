use orbit_types::{Action, DeltaPage, DraftHead, ErrorCode, IndexPage, Refusal, Submitted};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Delta(Box<DeltaPage>),
    IndexDelta(Box<IndexPage>),
    Saved(DraftHead),
    Submitted(Submitted),
    Failed(Failure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    /// No answer arrived. The server may have done what was asked.
    Lost,
    /// Something answered, but not in Orbit's words. This says nothing about the request.
    Unreadable,
    Refused(ErrorCode),
}

/// Reads the HTTP answer to `action`. Only a refusal in Orbit's own format can revoke access: a
/// proxy or a sign-in page in front of the server may also answer 403, and must not make the
/// client erase unsent edits.
pub fn read_reply(action: &Action, status: u16, body: &str) -> Reply {
    if status == 200 {
        return match action {
            Action::Delta { .. } => read(body, Reply::Delta),
            Action::IndexDelta { .. } => read(body, Reply::IndexDelta),
            Action::SaveDraft(_) => read(body, Reply::Saved),
            Action::SubmitGoal(_) => read(body, Reply::Submitted),
        };
    }
    Reply::Failed(match serde_json::from_str::<Refusal>(body) {
        Ok(refusal) => Failure::Refused(refusal.error),
        Err(_) if status >= 500 => Failure::Refused(ErrorCode::Unavailable),
        Err(_) => Failure::Unreadable,
    })
}

fn read<T: DeserializeOwned>(body: &str, reply: impl FnOnce(T) -> Reply) -> Reply {
    serde_json::from_str(body).map_or(Reply::Failed(Failure::Unreadable), reply)
}
