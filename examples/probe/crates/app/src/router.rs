use crate::{
    App,
    note::{self, NOTES},
    refusal::Refusal,
    summary,
};
use harness_client::Http;
use http::{
    HeaderValue, Method, Request, Response, StatusCode,
    header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, COOKIE, LOCATION, ORIGIN, SET_COOKIE},
};
use platform_identity::{
    Access, ApiRequest, Error, Host, Person, Requested, Secret, WebRequest, WebSession,
};
use probe_notes::read_save;
use serde::Deserialize;
use std::collections::HashMap;

/// One request and what its host brings.
pub struct Visit<'a, H> {
    pub host: Host<'a>,
    /// Sends requests to the harness.
    pub harness: H,
    /// The network address of the visitor.
    pub address: &'a str,
    /// Gets a reason without anything from the request.
    pub log: &'a (dyn Fn(String) + Sync),
}

type Answer = Response<Vec<u8>>;

/// The page after a sign-in. It belongs to this site, so the browser sends the strict cookie with
/// the next request, which it would not do after a redirect from the issuer.
const SIGNED_IN: &str = "<!doctype html><html lang=\"ko\"><meta charset=\"utf-8\">\
<meta http-equiv=\"refresh\" content=\"0;url=/\"><title>Intelligence Probe</title>\
<p>로그인했어요. <a href=\"/\">메모 열기</a></p></html>";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewDevice {
    name: String,
}

fn answer(status: StatusCode, kind: &'static str, body: impl Into<Vec<u8>>) -> Answer {
    let mut answer = Response::new(body.into());
    *answer.status_mut() = status;
    let headers = answer.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    answer
}
fn json(status: StatusCode, value: &impl serde::Serialize) -> Result<Answer, Refusal> {
    let body = serde_json::to_vec(value).map_err(|_| Refusal::Broken("an answer"))?;
    Ok(answer(status, "application/json", body))
}
fn go(to: &str) -> Result<Answer, Refusal> {
    let to = HeaderValue::from_str(to).map_err(|_| Refusal::Broken("an address"))?;
    let mut answer = answer(StatusCode::SEE_OTHER, "text/plain", "");
    answer.headers_mut().insert(LOCATION, to);
    Ok(answer)
}
fn with_cookies(mut answer: Answer, cookies: &[Secret]) -> Result<Answer, Refusal> {
    for cookie in cookies {
        let value = HeaderValue::from_str(cookie.expose());
        let mut value = value.map_err(|_| Refusal::Broken("a cookie"))?;
        value.set_sensitive(true);
        answer.headers_mut().append(SET_COOKIE, value);
    }
    Ok(answer)
}
fn signed_in(session: &WebSession) -> Result<Answer, Refusal> {
    let page = answer(StatusCode::OK, "text/html; charset=utf-8", SIGNED_IN);
    with_cookies(page, &session.set_cookies)
}

impl App {
    /// Answers every path below `/v1/`.
    pub async fn respond<H: Http>(&self, visit: Visit<'_, H>, request: Request<Vec<u8>>) -> Answer {
        let log = visit.log;
        // The browser opens these two itself, so a refusal goes to the page that can show it.
        let opened = request.uri().path().starts_with("/v1/sign-in");
        let refusal = match self.route(visit, request).await {
            Ok(answer) => return answer,
            Err(refusal) => refusal,
        };
        let (status, code) = refusal.answer();
        if status.is_server_error() || status == StatusCode::UNAUTHORIZED {
            log(format!("{code}: {}", refusal.reason()));
        }
        let shown = if opened {
            go(&format!("/?error={code}"))
        } else {
            json(status, &serde_json::json!({ "error": code }))
        };
        shown.unwrap_or_else(|_| answer(status, "text/plain", code))
    }

    async fn route<H: Http>(
        &self,
        visit: Visit<'_, H>,
        request: Request<Vec<u8>>,
    ) -> Result<Answer, Refusal> {
        let host = &visit.host;
        let (parts, body) = request.into_parts();
        let header = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
        let web = WebRequest {
            cookies: header(COOKIE.as_str()),
            assertion: header("cf-access-jwt-assertion"),
            origin: header(ORIGIN.as_str()),
            writes: !matches!(parts.method, Method::GET | Method::HEAD),
        };
        let api = ApiRequest {
            token: header(AUTHORIZATION.as_str()).and_then(|v| v.strip_prefix("Bearer ")),
            device: header("x-device"),
        };
        let text = || std::str::from_utf8(&body).map_err(|_| probe_notes::NoteError::Format);
        let format = |_| Refusal::Note(probe_notes::NoteError::Format);
        match (&parts.method, parts.uri.path()) {
            (&Method::POST, "/v1/sign-in") if web.assertion.is_some() => {
                let session = self
                    .identity
                    .open_session(host, &web, visit.address, None)
                    .await?;
                signed_in(&session)
            }
            (&Method::POST, "/v1/sign-in") => {
                let to = self
                    .identity
                    .begin_sign_in(host, web.origin, visit.address, None)
                    .await?;
                with_cookies(go(to.url.expose())?, &[to.set_cookie])
            }
            (&Method::GET, "/v1/sign-in/done") => {
                let query = parts.uri.query().unwrap_or_default();
                let query: HashMap<_, _> = url::form_urlencoded::parse(query.as_bytes()).collect();
                let get = |name: &str| query.get(name).map_or("", |v| v);
                let session = self
                    .identity
                    .finish_sign_in(host, web.cookies, get("state"), get("code"))
                    .await?;
                signed_in(&session)
            }
            (&Method::POST, "/v1/devices") => {
                let new: NewDevice = serde_json::from_slice(&body).map_err(format)?;
                let made = self
                    .identity
                    .register_device(host, api.token, visit.address, &new.name, None)
                    .await?;
                let credential = made.credential.expose();
                json(
                    StatusCode::CREATED,
                    &serde_json::json!({ "credential": credential }),
                )
            }
            (&Method::GET, "/v1/note") => {
                let who = self.who(host, &web, &api).await?;
                let access = self.open(host, &who).await?;
                json(StatusCode::OK, &note::read(&access).await?)
            }
            (&Method::PUT, "/v1/note") => {
                let who = self.who(host, &web, &api).await?;
                let access = self.open(host, &who).await?;
                let save = read_save(text()?)?;
                let note = note::save(&access, host.entropy, save).await?;
                json(StatusCode::OK, &note)
            }
            (&Method::POST, "/v1/summary") => {
                let who = self.who(host, &web, &api).await?;
                let access = self.open(host, &who).await?;
                let ask = serde_json::from_slice(&body).map_err(format)?;
                let runs = self.runs(visit.harness, who.id());
                let runs = runs.map_err(|_| Refusal::Broken("HARNESS_URL or HARNESS_ROUTE"))?;
                let note = summary::summarize(&access, host.entropy, &runs, ask).await?;
                json(StatusCode::OK, &note)
            }
            _ => Err(Refusal::NoRoute),
        }
    }

    /// A device names itself. Every other request must come from a web session.
    async fn who(
        &self,
        host: &Host<'_>,
        web: &WebRequest<'_>,
        api: &ApiRequest<'_>,
    ) -> Result<Person, Error> {
        if api.device.is_some() {
            self.identity.device(host, api).await
        } else {
            self.identity.session(host, web).await
        }
    }
    async fn open<'a>(&self, host: &Host<'a>, who: &Person) -> Result<Access<'a>, Error> {
        self.identity
            .open(host, who, &Requested::Personal, NOTES)
            .await
    }
}
