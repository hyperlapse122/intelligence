use http::StatusCode;
use platform_identity::Error;
use platform_store::StoreError;
use probe_notes::NoteError;

/// Why a request got no result.
pub enum Refusal {
    Identity(Error),
    Note(NoteError),
    /// The note is not the one that the person saw.
    Changed,
    /// Another request is working on the same summary.
    Busy,
    /// The model gave no usable answer. A new request may.
    NoSummary,
    /// Asking again with the same request id is safe.
    Unavailable(&'static str),
    Broken(&'static str),
    NoRoute,
}
impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        match error {
            Error::Store(StoreError::Conflict("version" | "absent")) => Self::Changed,
            error => Self::Identity(error),
        }
    }
}
impl From<NoteError> for Refusal {
    fn from(error: NoteError) -> Self {
        Self::Note(error)
    }
}
impl Refusal {
    /// For the log of the host.
    pub fn reason(&self) -> String {
        match self {
            Self::Identity(error) => error.to_string(),
            Self::Unavailable(what) | Self::Broken(what) => (*what).into(),
            other => other.answer().1.into(),
        }
    }
    /// The status, and the code that a client reads.
    pub fn answer(&self) -> (StatusCode, &'static str) {
        match self {
            Self::Identity(error) => match error {
                Error::SignIn(_) => (StatusCode::UNAUTHORIZED, "sign-in"),
                Error::Forbidden(_) => (StatusCode::FORBIDDEN, "forbidden"),
                Error::Limited => (StatusCode::TOO_MANY_REQUESTS, "limited"),
                Error::RequestReused => (StatusCode::CONFLICT, "request-reused"),
                Error::Issuer(_)
                | Error::Store(StoreError::Unavailable(_) | StoreError::Unknown) => {
                    (StatusCode::SERVICE_UNAVAILABLE, "unavailable")
                }
                _ => (StatusCode::INTERNAL_SERVER_ERROR, "broken"),
            },
            Self::Note(NoteError::Empty) => (StatusCode::BAD_REQUEST, "empty"),
            Self::Note(NoteError::TooLong) => (StatusCode::BAD_REQUEST, "too-long"),
            Self::Note(NoteError::Format) => (StatusCode::BAD_REQUEST, "format"),
            Self::Changed => (StatusCode::CONFLICT, "changed"),
            Self::Busy => (StatusCode::CONFLICT, "busy"),
            Self::NoSummary => (StatusCode::BAD_GATEWAY, "no-summary"),
            Self::Unavailable(_) => (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
            Self::Broken(_) => (StatusCode::INTERNAL_SERVER_ERROR, "broken"),
            Self::NoRoute => (StatusCode::NOT_FOUND, "no-route"),
        }
    }
}
