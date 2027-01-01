use super::*;
use crate::oauth::endpoint;
use intelligence_database::{
    entities::voice::{kat_calls, kat_owner},
    orm::{ColumnTrait, EntityTrait, QueryFilter, TransactionTrait},
    sqlite_connection,
};
const KAT: &str = "https://api.koreaaitel.com";
const TELNYX: &str = "https://api.telnyx.com";
const GITHUB: &str = "https://api.github.com";
struct Service<'a> {
    cfg: &'a V,
    origin: Url,
    token: &'a str,
    http: reqwest::Client,
}
impl<'a> Service<'a> {
    fn new(cfg: &'a V, default: &str) -> Result<Self> {
        let raw = cfg
            .get("origin")
            .map(string)
            .transpose()?
            .unwrap_or(default);
        let origin = endpoint(raw, false)?;
        ensure!(
            origin.path() == "/"
                && !raw
                    .split_once("://")
                    .unwrap()
                    .1
                    .trim_end_matches('/')
                    .contains('/')
        );
        if default == KAT {
            ensure!(raw == KAT || origin.scheme() == "http");
        }
        let token = string(&cfg["token"])?;
        ensure!(!token.is_empty() && token.bytes().all(|b| b.is_ascii_graphic()));
        Ok(Self {
            cfg,
            origin,
            token,
            http: client()?,
        })
    }
    async fn call(&self, path: &str, body: Option<V>, idem: Option<&str>) -> Result<V> {
        let url = self.origin.join(path)?;
        ensure!(self.origin.origin() == url.origin());
        let mut req = match body {
            Some(v) => self.http.post(url).json(&v),
            None => self.http.get(url),
        };
        if let Some(id) = idem {
            req = req.header("Idempotency-Key", json!(id).to_string());
        }
        let response = req
            .bearer_auth(self.token)
            .header("User-Agent", "intelligence")
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("integration unavailable"))?;
        let status = response.status().as_u16();
        ensure!(
            if path.starts_with("/v1/") {
                status == if idem.is_some() { 201 } else { 200 }
            } else {
                matches!(status, 200 | 201)
            },
            "integration returned HTTP {status}"
        );
        read(response, 2_000_000).await
    }
}
pub async fn execute(config: &V, name: &str, args: &V, key: &str) -> Result<String> {
    let fields: &[&str] = match name {
        "phone_call" => &["to", "purpose"],
        "phone_status" | "phone_cancel" => &["id"],
        "github_issue" => &["title", "body"],
        "device_action" => &["device", "action"],
        _ => bail!("unknown tool"),
    };
    ensure!(
        !key.trim().is_empty()
            && args.as_object().is_some_and(|o| o.len() == fields.len())
            && fields
                .iter()
                .all(|k| args[*k].as_str().is_some_and(|s| !s.trim().is_empty()))
    );
    let value = match name {
        "device_action" => {
            device(
                Service::new(&config["devices"][string(&args["device"])?], "")?,
                string(&args["action"])?,
                key,
            )
            .await?
        }
        "github_issue" => issue(Service::new(&config["github"], GITHUB)?, args).await?,
        _ => {
            let provider = config
                .get("phone_provider")
                .map(string)
                .transpose()?
                .unwrap_or("kat");
            let cfg = &config[provider];
            let secret = string(&cfg["handle_secret"])?.as_bytes();
            ensure!(secret.len() >= 32);
            match provider {
                "kat" => kat(Service::new(cfg, KAT)?, name, args, key, secret).await?,
                "telnyx" => telnyx(Service::new(cfg, TELNYX)?, name, args, key, secret).await?,
                _ => bail!("unknown provider"),
            }
        }
    };
    Ok(value.to_string())
}
async fn device(s: Service<'_>, action: &str, key: &str) -> Result<V> {
    let cmd = &s.cfg["actions"][action];
    let session = string(&s.cfg["session_id"])?;
    let expiry = s.cfg["expires_at_ms"].as_u64().context("invalid lease")?;
    let now = now()?.as_millis() as u64;
    ensure!(
        !session.is_empty()
            && now < expiry
            && expiry <= now + 120000
            && cmd.get("action").is_some()
            && cmd.get("postcondition").is_some()
    );
    let body = json!({
        "operationId":key,"sessionId":session,"deadlineAt":expiry.min(now+15000),
        "action":cmd["action"],"postcondition":cmd["postcondition"]
    });
    let result = s.call("/control", Some(body), None).await?;
    let state = string(&result["state"])?;
    ensure!(
        result["operationId"] == key
            && result["sessionId"] == session
            && matches!(state, "verified" | "accepted" | "failed" | "unknown")
    );
    if state == "verified" {
        ensure!(!string(&result["observationId"])?.is_empty())
    }
    Ok(json!({"state":state}))
}
fn words(text: &str) -> Vec<String> {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| {
            if s.ends_with("ss") {
                s
            } else {
                s.strip_suffix('s').unwrap_or(s)
            }
            .to_owned()
        })
        .collect()
}
async fn issue(s: Service<'_>, args: &V) -> Result<V> {
    let repo = string(&s.cfg["repository"])?;
    let (owner, project) = repo.split_once('/').context("invalid repo")?;
    ensure!(
        identifier(owner, usize::MAX)
            && !matches!(project, "" | "." | "..")
            && project
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    );
    let title = string(&args["title"])?.trim();
    let body = string(&args["body"])?.trim();
    let (verb, subject) = title.split_once(' ').context("invalid title")?;
    ensure!(
        matches!(
            verb,
            "access"
                | "analyze"
                | "convert"
                | "create"
                | "edit"
                | "export"
                | "import"
                | "monitor"
                | "organize"
                | "schedule"
                | "search"
                | "send"
                | "sync"
                | "transcribe"
        ) && matches!(
            subject,
            "audio"
                | "browser session"
                | "calendar events"
                | "chat history"
                | "contacts"
                | "documents"
                | "email"
                | "external data"
                | "files"
                | "images"
                | "messages"
                | "presentation slides"
                | "reminders"
                | "repository data"
                | "spreadsheets"
                | "tasks"
                | "video"
                | "web pages"
                | "workspace data"
        ) && matches!(
            body,
            "no integration"
                | "unsupported operation"
                | "unsupported format"
                | "manual step required"
                | "repeated failure"
        )
    );
    let marker = format!("Agent capability: {title}");
    let terms = words(title);
    let path = format!("/repos/{repo}/issues");
    let result = |row: &V, created: bool| -> Result<V> {
        let n = row["number"].as_u64().context("invalid number")?;
        ensure!(n > 0);
        Ok(json!({"url":format!("https://github.com/{repo}/issues/{n}"),"created":created}))
    };
    let mut opened = 0;
    for page in 1..=100 {
        let data = s
            .call(
                &format!("{path}?state=all&per_page=100&page={page}"),
                None,
                None,
            )
            .await?;
        let rows = data.as_array().context("invalid issues")?;
        ensure!(rows.len() <= 100);
        for row in rows {
            if row.get("pull_request").is_some() {
                continue;
            }
            let text = match row.get("body").context("missing body")? {
                V::Null => "",
                v => string(v)?,
            };
            ensure!(matches!(string(&row["state"])?, "open" | "closed"));
            let marked = text.starts_with("Agent capability: ");
            let heading = words(string(&row["title"])?);
            if text.split('\n').next() == Some(&marker)
                || terms.iter().all(|w| heading.contains(w))
                || !marked && words(text).windows(terms.len()).any(|w| w == terms)
            {
                return result(row, false);
            }
            if marked && row["state"] == "open" {
                opened += 1
            }
        }
        if rows.len() < 100 {
            ensure!(opened < 5, "five capability issues already open");
            let row=s.call(&path,Some(json!({"title":format!("Add capability to {title}"),"body":format!("{marker}\n\n{body}")})),None).await?;
            return result(&row, true);
        }
    }
    bail!("incomplete issue scan")
}

async fn telnyx(s: Service<'_>, name: &str, args: &V, key: &str, secret: &[u8]) -> Result<V> {
    let handle = |id: &str| -> Result<String> {
        ensure!(
            (1..=512).contains(&id.len())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_:+/=-".contains(&b))
        );
        Ok(format!("{id}.{}", sign(secret, id)))
    };
    let bytes = hex::decode(&sign(secret, &format!("{name}:{key}"))[..32])?;
    let command = uuid::Builder::from_random_bytes(bytes.try_into().unwrap())
        .into_uuid()
        .to_string();
    if name == "phone_call" {
        let target = string(&args["to"])?;
        ensure!(
            (8..=16).contains(&target.len())
                && target.starts_with('+')
                && !target.starts_with("+0")
                && target[1..].bytes().all(|b| b.is_ascii_digit())
                && s.cfg["destinations"]
                    .as_array()
                    .is_some_and(|a| a.contains(&args["to"]))
        );
        let body = json!({
            "from":string(&s.cfg["from"])?,"connection_id":string(&s.cfg["connection_id"])?,
            "to":target,"command_id":command,"timeout_secs":30,"time_limit_secs":300,
            "retry_on_timeout":false
        });
        let data = s.call("/v2/calls", Some(body), None).await?;
        return Ok(
            json!({"id":handle(string(&data["data"]["call_control_id"])?)?,"state":"submitted"}),
        );
    }
    let raw = string(&args["id"])?;
    let id = raw.split_once('.').context("invalid handle")?.0;
    ensure!(same(&handle(id)?, raw));
    let path = format!(
        "/v2/calls/{}",
        url::form_urlencoded::byte_serialize(id.as_bytes()).collect::<String>()
    );
    if name == "phone_cancel" {
        let data = s
            .call(
                &format!("{path}/actions/hangup"),
                Some(json!({"command_id":command})),
                None,
            )
            .await?;
        ensure!(data["data"]["result"] == "ok");
        return Ok(json!({"state":"hangup-requested"}));
    }
    let result = s.call(&path, None, None).await?;
    let alive = &result["data"]["is_alive"];
    ensure!(alive.is_boolean());
    Ok(json!({"is_alive":alive}))
}
pub fn domestic(number: &str) -> Result<String> {
    intelligence_voice::kat::domestic(number).map_err(|_| anyhow::anyhow!("invalid number"))
}
const ACTIVE: [&str; 4] = ["queued", "initiated", "ringing", "in-progress"];
fn terminal(state: &str) -> bool {
    matches!(
        state,
        "completed" | "busy" | "canceled" | "failed" | "no-answer" | "rejected" | "expired"
    )
}
async fn kat(s: Service<'_>, name: &str, args: &V, key: &str, secret: &[u8]) -> Result<V> {
    let cfg = s.cfg;
    let account = string(&cfg["account_id"])?;
    let caller = domestic(string(&cfg["from"])?)?;
    ensure!(identifier(account, 128) && caller.starts_with("070") && caller.len() == 11);
    let handle = |id: &str| kat_handle(secret, account, &caller, id);
    let path = format!("/v1/accounts/{account}/calls");
    let operation = intelligence_voice::kat::operation(secret, account, &caller, key)
        .map_err(|_| anyhow::anyhow!("invalid operation"))?;
    let journal = if let Some(file) = cfg.get("call_store") {
        let file = std::path::Path::new(string(file)?);
        let origin = string(&cfg["callback_origin"])?;
        ensure!(
            file.is_absolute()
                && endpoint(origin, false)?.scheme() == "https"
                && !origin[8..].contains('/')
                && !string(&cfg["webhook_secret"])?.is_empty()
        );
        let opts = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(file)
            .create_if_missing(true);
        let db = sqlx::SqlitePool::connect_with(opts).await?;
        let j = intelligence_voice::journal::Journal::open(db.clone(), account, &caller)
            .await
            .map_err(|_| anyhow::anyhow!("invalid journal owner"))?;
        Some((sqlite_connection(&db), j, origin))
    } else {
        None
    };
    let data = if name == "phone_call" {
        let target = domestic(string(&args["to"])?)?;
        let destinations = cfg["destinations"]
            .as_array()
            .context("missing destinations")?
            .iter()
            .map(|n| domestic(string(n)?))
            .collect::<Result<Vec<_>>>()?;
        ensure!(destinations.contains(&target));
        let mut body = json!({"From":caller,"To":target,"Timeout":30,"Record":false});
        let routes = ["voice_url", "agent_id", "call_flow_id"]
            .iter()
            .filter(|k| cfg.get(**k).is_some())
            .count();
        ensure!(routes <= 1);
        for (field, wire) in [("agent_id", "AgentId"), ("call_flow_id", "CallFlowId")] {
            if let Some(v) = cfg.get(field) {
                ensure!(identifier(string(v)?, 128));
                body[wire] = v.clone();
            }
        }
        if cfg.get("agent_id").is_some() && cfg["send_purpose"] == true {
            ensure!(string(&args["purpose"])?.chars().count() <= 4000);
            body["CallContext"] = json!({"Instruction":args["purpose"]});
        }
        for (field, wire) in [("voice_url", "Url"), ("status_url", "StatusCallback")] {
            if let Some(v) = cfg.get(field) {
                ensure!(endpoint(string(v)?, true)?.scheme() == "https");
                body[wire] = v.clone();
            }
        }
        if let Some((_, j, origin)) = &journal {
            ensure!(routes == 0 && cfg.get("status_url").is_none());
            j.reserve(&operation, &target, now()?.as_secs() as i64)
                .await
                .map_err(|_| anyhow::anyhow!("call reservation failed"))?;
            body["Url"] = json!(format!("{origin}/voice/{operation}"));
            body["StatusCallback"] = json!(format!("{origin}/status/{operation}"));
        }
        if body.get("Url").is_some() {
            body["Method"] = json!("POST")
        }
        if body.get("StatusCallback").is_some() {
            body["StatusCallbackEvent"] = json!("initiated ringing answered completed")
        }
        let data = s.call(&path, Some(body), Some(&operation)).await?;
        ensure!(domestic(string(&data["to"])?)? == target);
        data
    } else {
        let raw = string(&args["id"])?;
        let id = raw.split('.').nth(1).context("invalid handle")?;
        ensure!(same(&handle(id)?, raw));
        let body = (name == "phone_cancel").then(|| json!({"Status":"completed"}));
        let data = s.call(&format!("{path}/{id}"), body, None).await?;
        ensure!(data["callId"] == id);
        data
    };
    let id = string(&data["callId"])?;
    let status = string(&data["status"])?;
    if name != "phone_cancel" {
        ensure!(
            data["accountId"] == account
                && domestic(string(&data["from"])?)? == caller
                && data["direction"] == "outbound"
                && data["recording"] == false
                && (data["recordingUrl"].is_null() || data["recordingUrl"] == "")
        );
    }
    ensure!(terminal(status) || name != "phone_cancel" && ACTIVE.contains(&status));
    let mut result = json!({"id":handle(id)?,"state":status,"is_alive":ACTIVE.contains(&status)});
    if let Some((db, journal, _)) = journal {
        let op = if name == "phone_call" {
            operation
        } else {
            kat_calls::Entity::find()
                .filter(kat_calls::Column::CallId.eq(id))
                .one(&db)
                .await?
                .context("Unknown call in journal")?
                .operation
        };
        let duration = match &data["duration"] {
            V::Null => None,
            V::String(raw)
                if (1..=8).contains(&raw.len()) && raw.bytes().all(|b| b.is_ascii_digit()) =>
            {
                Some(raw.parse()?)
            }
            n => Some(n.as_u64().context("invalid call duration")?),
        };
        journal
            .observe(&op, id, status, duration)
            .await
            .map_err(|_| anyhow::anyhow!("invalid journal transition"))?;
        let kat_calls::Model {
            state,
            duration,
            delivered,
            ..
        } = kat_calls::Entity::find()
            .filter(kat_calls::Column::CallId.eq(id))
            .one(&db)
            .await?
            .context("Unknown call in journal")?;
        result["is_alive"] = json!(ACTIVE.contains(&state.as_str()));
        result["state"] = json!(state);
        result["duration_seconds"] = json!(duration);
        result["playback_confirmed"] = json!(delivered != 0);
    }
    Ok(result)
}

fn kat_handle(secret: &[u8], account: &str, caller: &str, id: &str) -> Result<String> {
    ensure!(identifier(id, 128));
    Ok(format!(
        "kat.{id}.{}",
        sign(secret, &format!("kat:{account}:{caller}:{id}"))
    ))
}
/// Recover a provider outcome from the account's journal without placing a call.
pub async fn recover_kat(cfg: &V, key: &str) -> Result<Option<V>> {
    let secret = string(&cfg["handle_secret"])?.as_bytes();
    let account = string(&cfg["account_id"])?;
    let caller = domestic(string(&cfg["from"])?)?;
    let op = intelligence_voice::kat::operation(secret, account, &caller, key)
        .map_err(|_| anyhow::anyhow!("invalid operation"))?;
    let path = std::path::Path::new(string(&cfg["call_store"])?);
    ensure!(path.is_absolute());
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(path)
        .read_only(true);
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let db = sqlite_connection(&pool).begin().await?;
    let owner = kat_owner::Entity::find_by_id(1)
        .one(&db)
        .await?
        .context("Missing call journal owner")?;
    ensure!(owner.account.as_deref() == Some(account) && owner.caller.as_deref() == Some(&caller));
    let row = kat_calls::Entity::find_by_id(op)
        .filter(kat_calls::Column::CallId.is_not_null())
        .one(&db)
        .await?;
    db.commit().await?;
    let Some(kat_calls::Model {
        call_id: Some(id),
        state,
        duration,
        delivered,
        ..
    }) = row
    else {
        return Ok(None);
    };
    Ok(Some(
        json!({"id":kat_handle(secret,account,&caller,&id)?,"state":state,"duration_seconds":duration,"playback_confirmed":delivered != 0,"is_alive":ACTIVE.contains(&state.as_str())}),
    ))
}
