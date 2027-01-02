//! Tenant grants stay in host configuration. Only the selected models enter a checkpoint.
use crate::Run;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    Low,
    Medium,
    High,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub model: String,
    pub fallback: Option<String>,
    pub max_tokens: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub alias: String,
    pub primary: Target,
    pub delegate: Target,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "tool_set"
    )]
    pub tools: Option<BTreeSet<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "tool_set"
    )]
    pub delegate_tools: Option<BTreeSet<String>>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    alias: String,
    tenants: Vec<String>,
    primary: Target,
    delegate: Target,
    #[serde(default, deserialize_with = "tool_set")]
    tools: Option<BTreeSet<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "tool_set"
    )]
    delegate_tools: Option<BTreeSet<String>>,
}

/// Who asks for a route, and the routes that their request may use.
#[derive(Clone, Copy)]
pub struct Caller<'a> {
    pub space: &'a str,
    pub routes: &'a BTreeSet<String>,
}

#[derive(Clone)]
pub struct Catalog(BTreeMap<String, Entry>);

fn label(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

fn tool_set<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<BTreeSet<String>>, D::Error> {
    let mut tools = BTreeSet::new();
    for name in Vec::<String>::deserialize(de)? {
        if !crate::TOOLS
            .iter()
            .chain(crate::EXTERNAL.iter())
            .any(|(tool, _)| *tool == name)
            || !tools.insert(name)
        {
            return Err(serde::de::Error::custom("Unknown or duplicate route tool"));
        }
    }
    Ok(Some(tools))
}
impl Route {
    pub fn delegate_permits(&self, name: &str) -> bool {
        matches!(name, "memory_get" | "artifact_get")
            && self.permits("delegate")
            && self.permits(name)
            && self
                .delegate_tools
                .as_ref()
                .is_some_and(|set| set.contains(name))
    }
    pub fn permits(&self, name: &str) -> bool {
        self.tools.as_ref().is_none_or(|tools| tools.contains(name))
    }
}
/// Only explicit provider names select the shared gateway compatibility endpoint.
pub fn compatible(body: &Value) -> bool {
    body["model"]
        .as_str()
        .is_some_and(|m| m.starts_with("anthropic/") || m.starts_with("openai/"))
}
impl Target {
    /// Apply the pinned route to a model request on either host.
    pub fn prepare(&self, body: &mut Value) -> Result<(), &'static str> {
        let fields = body.as_object_mut().ok_or("Invalid completion request")?;
        fields.insert("model".into(), json!(self.model));
        fields.insert("stream".into(), json!(false));
        fields.remove("reasoning_effort");
        fields.remove("max_tokens");
        fields.remove("max_completion_tokens");
        let limit = if let Some(effort) = self.reasoning_effort {
            fields.insert("reasoning_effort".into(), json!(effort));
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        fields.insert(limit.into(), json!(self.max_tokens));
        Ok(())
    }
    pub fn fallback_for(&self, status: u16) -> Option<&str> {
        match status {
            429 | 503 => self.fallback.as_deref(),
            _ => None,
        }
    }

    fn valid(&self) -> bool {
        let model = |value: &str| {
            (1..=128).contains(&value.len())
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_./:@".contains(&b))
        };
        model(&self.model)
            && (1..=2048).contains(&self.max_tokens)
            && self
                .fallback
                .as_ref()
                .is_none_or(|v| model(v) && v != &self.model)
    }
}

impl Catalog {
    pub fn load(
        config: Option<&str>,
        model: String,
        fallback: Option<String>,
    ) -> Result<Self, &'static str> {
        let entries = match config {
            Some(raw) if !raw.is_empty() => {
                let rows: Vec<Entry> =
                    serde_json::from_str(raw).map_err(|_| "Invalid model catalog")?;
                let mut entries = BTreeMap::new();
                for entry in rows {
                    let name = entry.alias.clone();
                    if entries.insert(name, entry).is_some() {
                        return Err("Duplicate model route");
                    }
                }
                entries
            }
            _ => {
                let target = Target {
                    model,
                    fallback: fallback.filter(|s| !s.is_empty()),
                    max_tokens: 2048,
                    reasoning_effort: None,
                };
                BTreeMap::from([(
                    "default".into(),
                    Entry {
                        alias: "default".into(),
                        tenants: vec!["*".into()],
                        primary: target.clone(),
                        delegate: target,
                        tools: None,
                        delegate_tools: None,
                    },
                )])
            }
        };
        if entries.is_empty()
            || entries.len() > 64
            || entries.iter().any(|(name, e)| {
                !label(name)
                    || e.delegate_tools.as_ref().is_some_and(|set| {
                        set.iter().any(|name| {
                            !matches!(name.as_str(), "memory_get" | "artifact_get")
                                || e.tools.as_ref().is_some_and(|allowed| {
                                    !allowed.contains(name) || !allowed.contains("delegate")
                                })
                        })
                    })
                    || !e.primary.valid()
                    || !e.delegate.valid()
                    || e.tenants.is_empty()
                    || e.tenants
                        .iter()
                        .any(|t| !label(t) && !(t == "*" && e.tenants.len() == 1))
            })
        {
            return Err("Invalid model catalog");
        }
        Ok(Self(entries))
    }

    pub fn select(&self, caller: Caller<'_>, alias: Option<&str>) -> Option<Route> {
        let alias = alias.unwrap_or("default");
        if !caller.routes.contains(alias) {
            return None;
        }
        let e = self.0.get(alias)?;
        e.tenants
            .iter()
            .any(|t| t == "*" || t == caller.space)
            .then(|| Route {
                alias: alias.to_owned(),
                primary: e.primary.clone(),
                delegate: e.delegate.clone(),
                tools: e.tools.clone(),
                delegate_tools: e.delegate_tools.clone(),
            })
    }

    pub fn check(&self, caller: Caller<'_>, run: &mut Run) -> bool {
        let Some(route) = self.select(caller, run.route.as_ref().map(|r| r.alias.as_str())) else {
            return false;
        };
        if run
            .child
            .as_ref()
            .is_some_and(|child| !route.delegate_permits(&child.call.name))
            || run.pending.iter().any(|c| !route.permits(&c.name))
        {
            return false;
        }
        if let Some(pin) = &run.route {
            return pin == &route;
        }
        run.route = Some(route);
        true
    }
}

impl Run {
    pub fn target(&self) -> Option<&Target> {
        let route = self.route.as_ref()?;
        Some(
            if self.pending.front().is_some_and(|c| c.name == "delegate") {
                &route.delegate
            } else {
                &route.primary
            },
        )
    }
}
