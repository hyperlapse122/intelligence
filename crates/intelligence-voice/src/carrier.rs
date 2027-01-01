//! KAT outbound calls require an explicit destination allowlist and journal reservation.
use crate::{journal::Journal, kat};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::time::Duration;
#[derive(Debug)]
pub enum Error {
    Invalid,
    Conflict,
    Network,
    Response,
}
pub struct Kat {
    account: String,
    caller: String,
    token: String,
    secret: Vec<u8>,
    origin: url::Url,
    destinations: Vec<String>,
}
impl Kat {
    pub fn new(
        account: &str,
        caller: &str,
        token: &str,
        secret: &[u8],
        origin: &str,
        destinations: &[String],
    ) -> Result<Self, Error> {
        let url = url::Url::parse(origin).map_err(|_| Error::Invalid)?;
        if !(url.as_str() == "https://api.koreaaitel.com/"
            || (url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "::1"))
                && url.path() == "/"))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || token.is_empty()
            || !token.bytes().all(|b| b.is_ascii_graphic())
            || secret.len() < 32
        {
            return Err(Error::Invalid);
        }
        let caller = kat::domestic(caller).map_err(|_| Error::Invalid)?;
        if caller.len() != 11 || !caller.starts_with("070") {
            return Err(Error::Invalid);
        }
        let destinations = destinations
            .iter()
            .map(|n| kat::domestic(n).map_err(|_| Error::Invalid))
            .collect::<Result<Vec<_>, _>>()?;
        kat::operation(secret, account, &caller, "probe").map_err(|_| Error::Invalid)?;
        Ok(Self {
            account: account.into(),
            caller,
            token: token.into(),
            secret: secret.into(),
            origin: url,
            destinations,
        })
    }
    async fn request(
        &self,
        id: Option<&str>,
        body: Option<Value>,
        operation: Option<&str>,
        status: u16,
    ) -> Result<Value, Error> {
        let mut url = self
            .origin
            .join(&format!("v1/accounts/{}/calls", self.account))
            .map_err(|_| Error::Invalid)?;
        if let Some(id) = id {
            url.path_segments_mut()
                .map_err(|_| Error::Invalid)?
                .push(id);
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|_| Error::Invalid)?;
        let mut request = if body.is_some() {
            client.post(url)
        } else {
            client.get(url)
        }
        .bearer_auth(&self.token)
        .header("Accept", "application/json");
        if let Some(value) = body {
            request = request.json(&value)
        }
        if let Some(key) = operation {
            request = request.header("Idempotency-Key", format!("\"{key}\""));
        }
        let response = request.send().await.map_err(|_| Error::Network)?;
        if response.status().as_u16() != status {
            return Err(Error::Response);
        }
        let mut stream = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| Error::Network)?;
            if bytes.len() + chunk.len() > 2_000_000 {
                return Err(Error::Response);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| Error::Response)
    }
    pub async fn dial(
        &self,
        journal: &Journal,
        key: &str,
        target: &str,
        callback_origin: &str,
        now: i64,
    ) -> Result<Value, Error> {
        if journal.account() != self.account || journal.caller() != self.caller {
            return Err(Error::Invalid);
        }
        let target = kat::domestic(target).map_err(|_| Error::Invalid)?;
        if !self.destinations.contains(&target) {
            return Err(Error::Invalid);
        }
        let origin = url::Url::parse(callback_origin).map_err(|_| Error::Invalid)?;
        if origin.scheme() != "https"
            || origin.host_str().is_none()
            || origin.path() != "/"
            || origin.query().is_some()
            || origin.fragment().is_some()
            || !origin.username().is_empty()
        {
            return Err(Error::Invalid);
        }
        let operation = kat::operation(&self.secret, &self.account, &self.caller, key)
            .map_err(|_| Error::Invalid)?;
        journal
            .reserve(&operation, &target, now)
            .await
            .map_err(|_| Error::Conflict)?;
        let payload = json!({"From":self.caller,"To":target,"Timeout":30,"Record":false,"Url":format!("{callback_origin}/voice/{operation}"),"StatusCallback":format!("{callback_origin}/status/{operation}"),"Method":"POST","StatusCallbackEvent":"initiated ringing answered completed"});
        let result = self
            .request(None, Some(payload), Some(&operation), 201)
            .await?;
        self.validate(&result, Some(&target))?;
        let id = result["callId"].as_str().ok_or(Error::Response)?;
        journal
            .observe(
                &operation,
                id,
                result["status"].as_str().ok_or(Error::Response)?,
                result["duration"].as_u64(),
            )
            .await
            .map_err(|_| Error::Conflict)?;
        Ok(
            json!({"id":kat::handle(&self.secret,&self.account,&self.caller,id).map_err(|_|Error::Response)?,"state":result["status"]}),
        )
    }
    fn validate(&self, value: &Value, target: Option<&str>) -> Result<(), Error> {
        let number = |field: &str| value[field].as_str().and_then(|v| kat::domestic(v).ok());
        let status = value["status"].as_str().ok_or(Error::Response)?;
        if value["accountId"] != self.account
            || number("from").as_deref() != Some(&self.caller)
            || target.is_some_and(|t| number("to").as_deref() != Some(t))
            || value["direction"] != "outbound"
            || value["recording"] != false
            || value
                .get("recordingUrl")
                .is_some_and(|v| !v.is_null() && v.as_str() != Some(""))
            || !matches!(
                status,
                "queued"
                    | "initiated"
                    | "ringing"
                    | "in-progress"
                    | "completed"
                    | "busy"
                    | "no-answer"
                    | "failed"
                    | "canceled"
                    | "rejected"
                    | "expired"
            )
        {
            return Err(Error::Response);
        }
        kat::handle(
            &self.secret,
            &self.account,
            &self.caller,
            value["callId"].as_str().ok_or(Error::Response)?,
        )
        .map_err(|_| Error::Response)?;
        Ok(())
    }
    pub async fn status(&self, handle: &str) -> Result<Value, Error> {
        let id = kat::verify_handle(&self.secret, &self.account, &self.caller, handle)
            .map_err(|_| Error::Invalid)?;
        let value = self.request(Some(id), None, None, 200).await?;
        self.validate(&value, None)?;
        if value["callId"] != id {
            return Err(Error::Response);
        }
        Ok(value)
    }
    pub async fn cancel(&self, handle: &str) -> Result<Value, Error> {
        let id = kat::verify_handle(&self.secret, &self.account, &self.caller, handle)
            .map_err(|_| Error::Invalid)?;
        let value = self
            .request(Some(id), Some(json!({"Status":"completed"})), None, 200)
            .await?;
        if value["callId"] != id
            || !matches!(
                value["status"].as_str(),
                Some(
                    "completed"
                        | "busy"
                        | "no-answer"
                        | "failed"
                        | "canceled"
                        | "rejected"
                        | "expired"
                )
            )
        {
            return Err(Error::Response);
        }
        Ok(value)
    }
}

/// Optional Telnyx adapter. A fixed destination allowlist applies before dialing.
pub struct Telnyx {
    origin: url::Url,
    token: String,
    secret: Vec<u8>,
    caller: String,
    connection: String,
    destinations: Vec<String>,
}
impl Telnyx {
    pub fn new(
        origin: &str,
        token: &str,
        secret: &[u8],
        caller: &str,
        connection: &str,
        destinations: &[String],
    ) -> Result<Self, Error> {
        let url = url::Url::parse(origin).map_err(|_| Error::Invalid)?;
        if !(url.as_str() == "https://api.telnyx.com/"
            || (url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "::1"))
                && url.path() == "/"))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || token.is_empty()
            || !token.bytes().all(|b| b.is_ascii_graphic())
            || secret.len() < 32
            || caller.is_empty()
            || connection.is_empty()
        {
            return Err(Error::Invalid);
        }
        if destinations.iter().any(|s| !e164(s)) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            origin: url,
            token: token.into(),
            secret: secret.into(),
            caller: caller.into(),
            connection: connection.into(),
            destinations: destinations.into(),
        })
    }
    fn mac(&self, body: &str) -> Vec<u8> {
        use hmac::{Hmac, Mac};
        use sha2::Sha256;
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&self.secret).expect("HMAC accepts any key length");
        mac.update(body.as_bytes());
        mac.finalize().into_bytes().to_vec()
    }
    fn handle(&self, id: &str) -> Result<String, Error> {
        if id.is_empty()
            || id.len() > 512
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_:+/=-".contains(&b))
        {
            return Err(Error::Invalid);
        }
        let digest = self
            .mac(id)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        Ok(format!("{id}.{digest}"))
    }
    fn verify<'a>(&self, handle: &'a str) -> Result<&'a str, Error> {
        use subtle::ConstantTimeEq;
        let (id, _) = handle.split_once('.').ok_or(Error::Invalid)?;
        let expected = self.handle(id)?;
        if !bool::from(expected.as_bytes().ct_eq(handle.as_bytes())) {
            return Err(Error::Invalid);
        }
        Ok(id)
    }
    fn command(&self, name: &str, key: &str) -> String {
        let digest = self.mac(&format!("{name}:{key}"));
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&digest[..16]);
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        uuid::Uuid::from_bytes(bytes).to_string()
    }
    async fn request(
        &self,
        id: Option<&str>,
        hangup: bool,
        body: Option<Value>,
    ) -> Result<Value, Error> {
        let mut url = self.origin.join("v2/calls").map_err(|_| Error::Invalid)?;
        if let Some(id) = id {
            let mut path = url.path_segments_mut().map_err(|_| Error::Invalid)?;
            path.push(id);
            if hangup {
                path.push("actions").push("hangup");
            }
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|_| Error::Invalid)?;
        let mut req = if body.is_some() {
            client.post(url)
        } else {
            client.get(url)
        }
        .bearer_auth(&self.token);
        if let Some(body) = body {
            req = req.json(&body)
        }
        let response = req.send().await.map_err(|_| Error::Network)?;
        if !matches!(response.status().as_u16(), 200 | 201) {
            return Err(Error::Response);
        }
        let mut stream = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| Error::Network)?;
            if bytes.len() + chunk.len() > 2_000_000 {
                return Err(Error::Response);
            }
            bytes.extend_from_slice(&chunk)
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| Error::Response)?;
        value.get("data").cloned().ok_or(Error::Response)
    }
    pub async fn dial(&self, key: &str, destination: &str) -> Result<Value, Error> {
        if !e164(destination) || !self.destinations.iter().any(|s| s == destination) {
            return Err(Error::Invalid);
        }
        let data=self.request(None,false,Some(json!({"from":self.caller,"to":destination,"connection_id":self.connection,"command_id":self.command("phone_call",key),"timeout_secs":30,"time_limit_secs":300,"retry_on_timeout":false}))).await?;
        let handle = self.handle(data["call_control_id"].as_str().ok_or(Error::Response)?)?;
        Ok(json!({"id":handle,"state":"submitted"}))
    }
    pub async fn status(&self, handle: &str) -> Result<Value, Error> {
        let id = self.verify(handle)?;
        let data = self.request(Some(id), false, None).await?;
        Ok(json!({"is_alive":data["is_alive"].as_bool().ok_or(Error::Response)?}))
    }
    pub async fn cancel(&self, handle: &str, key: &str) -> Result<Value, Error> {
        let id = self.verify(handle)?;
        let data = self
            .request(
                Some(id),
                true,
                Some(json!({"command_id":self.command("phone_cancel",key)})),
            )
            .await?;
        if data["result"] != "ok" {
            return Err(Error::Response);
        }
        Ok(json!({"state":"hangup-requested"}))
    }
}
fn e164(s: &str) -> bool {
    let b = s.as_bytes();
    (8..=16).contains(&b.len())
        && b[0] == b'+'
        && (b'1'..=b'9').contains(&b[1])
        && b[2..].iter().all(u8::is_ascii_digit)
}
