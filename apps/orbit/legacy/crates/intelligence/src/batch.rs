use crate::Error;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_ITEMS: usize = 1024;
const MAX_TEXT: usize = 65536;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub text: String,
    pub citation: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "StoredBatch")]
pub struct Batch {
    pub(crate) origin: String,
    pub(crate) items: BTreeMap<String, Item>,
}

#[derive(Deserialize)]
struct StoredBatch {
    origin: String,
    items: BTreeMap<String, Item>,
}

#[derive(Deserialize)]
struct Issue {
    number: u64,
    title: String,
    body: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    ts: String,
    text: String,
}

fn records<T: serde::de::DeserializeOwned>(json: &str) -> Result<Vec<T>, Error> {
    if json.len() > 8 * 1024 * 1024 {
        return Err(Error::Invalid);
    }
    let rows: Vec<T> = serde_json::from_str(json).map_err(|_| Error::Invalid)?;
    if rows.len() > MAX_ITEMS {
        return Err(Error::Invalid);
    }
    Ok(rows)
}

fn slug(value: &str) -> bool {
    (1..=100).contains(&value.len())
        && !matches!(value, "." | "..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

enum Provider<'a> {
    Documents,
    Github(&'a str),
    Slack(&'a str, &'a str),
}

impl Provider<'_> {
    fn origin(&self) -> Result<String, Error> {
        match self {
            Self::Documents => Ok("documents".into()),
            Self::Github(repo)
                if repo
                    .split_once('/')
                    .is_some_and(|(owner, name)| slug(owner) && slug(name)) =>
            {
                Ok(format!("github:{repo}"))
            }
            Self::Slack(workspace, channel)
                if workspace.len() <= 63
                    && slug(workspace)
                    && !workspace.contains(['.', '_'])
                    && !workspace.starts_with('-')
                    && !workspace.ends_with('-')
                    && slug(channel) =>
            {
                Ok(format!("slack:{workspace}/{channel}"))
            }
            _ => Err(Error::Invalid),
        }
    }

    fn citation(&self, id: &str, title: &str) -> Result<String, Error> {
        match self {
            Self::Documents
                if id.len() <= 4096
                    && title == id
                    && !id.contains(['\\', ':', '?', '#', '%'])
                    && !id.contains(char::is_control)
                    && id
                        .split('/')
                        .all(|part| !matches!(part, "" | "." | "..") && part.trim() == part) =>
            {
                Ok(id.into())
            }
            Self::Github(repo)
                if id
                    .parse::<u64>()
                    .is_ok_and(|n| n > 0 && n.to_string() == id)
                    && !title.trim().is_empty()
                    && title.len() <= MAX_TEXT =>
            {
                Ok(format!("https://github.com/{repo}/issues/{id}"))
            }
            Self::Slack(workspace, channel) if title == *channel => {
                let (seconds, micros) = id.split_once('.').ok_or(Error::Invalid)?;
                if !(1..=19).contains(&seconds.len())
                    || micros.len() != 6
                    || !seconds
                        .bytes()
                        .chain(micros.bytes())
                        .all(|b| b.is_ascii_digit())
                {
                    return Err(Error::Invalid);
                }
                Ok(format!(
                    "https://{workspace}.slack.com/archives/{channel}/p{seconds}{micros}"
                ))
            }
            _ => Err(Error::Invalid),
        }
    }
}

impl Batch {
    fn build(
        provider: Provider<'_>,
        rows: impl Iterator<Item = (String, String, String)>,
    ) -> Result<Self, Error> {
        let origin = provider.origin()?;
        let mut items = BTreeMap::new();
        for (id, title, text) in rows {
            if items.len() >= MAX_ITEMS || text.len() > MAX_TEXT || items.contains_key(&id) {
                return Err(Error::Invalid);
            }
            let citation = provider.citation(&id, &title)?;
            items.insert(
                id.clone(),
                Item {
                    id,
                    title,
                    text,
                    citation,
                },
            );
        }
        Ok(Self { origin, items })
    }

    /// Supply relative document paths and their complete UTF-8 text.
    pub fn documents(files: &[(&str, &str)]) -> Result<Self, Error> {
        if files.len() > MAX_ITEMS
            || files
                .iter()
                .any(|(path, text)| path.len() > 4096 || text.len() > MAX_TEXT)
        {
            return Err(Error::Invalid);
        }
        Self::build(
            Provider::Documents,
            files
                .iter()
                .map(|&(path, text)| (path.into(), path.into(), text.into())),
        )
    }

    /// Import an issue array from one owner/repository. A missing or null body is empty.
    pub fn github(repo: &str, json: &str) -> Result<Self, Error> {
        Self::build(
            Provider::Github(repo),
            records::<Issue>(json)?.into_iter().map(|issue| {
                (
                    issue.number.to_string(),
                    issue.title,
                    issue.body.unwrap_or_default(),
                )
            }),
        )
    }

    /// Supply a workspace subdomain, channel ID and message array with string timestamps.
    pub fn slack(workspace: &str, channel: &str, json: &str) -> Result<Self, Error> {
        Self::build(
            Provider::Slack(workspace, channel),
            records::<Message>(json)?
                .into_iter()
                .map(|message| (message.ts, channel.into(), message.text)),
        )
    }
}

impl TryFrom<StoredBatch> for Batch {
    type Error = &'static str;

    fn try_from(batch: StoredBatch) -> Result<Self, Self::Error> {
        let invalid = "invalid source batch";
        let provider = match batch.origin.split_once(':') {
            None if batch.origin == "documents" => Provider::Documents,
            Some(("github", repo)) => Provider::Github(repo),
            Some(("slack", source)) => {
                let (workspace, channel) = source.split_once('/').ok_or(invalid)?;
                Provider::Slack(workspace, channel)
            }
            _ => return Err(invalid),
        };
        provider.origin().map_err(|_| invalid)?;
        if batch.items.len() > MAX_ITEMS {
            return Err(invalid);
        }
        for (id, item) in &batch.items {
            if id != &item.id
                || item.text.len() > MAX_TEXT
                || provider.citation(id, &item.title).map_err(|_| invalid)? != item.citation
            {
                return Err(invalid);
            }
        }
        Ok(Self {
            origin: batch.origin,
            items: batch.items,
        })
    }
}
