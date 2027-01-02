//! Tenant grants stay in host configuration. Only the selected models enter a checkpoint.
use crate::{
    Run,
    provider::{End, Provider, Reply},
};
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
    pub provider: Provider,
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
impl Target {
    /// Apply the pinned route to a model request on either host.
    pub fn prepare(&self, body: &mut Value) -> Result<(), &'static str> {
        let fields = body.as_object_mut().ok_or("Invalid completion request")?;
        fields.insert("model".into(), json!(self.model));
        fields.insert("stream".into(), json!(false));
        fields.insert("max_tokens".into(), json!(self.max_tokens));
        if let Some(effort) = self.reasoning_effort {
            fields.insert("reasoning_effort".into(), json!(effort));
        }
        Ok(())
    }
    /// Another model at the same provider. A route never moves a prompt to a second provider by
    /// itself.
    pub fn fallback_for(&self, reply: &Reply) -> Option<&str> {
        matches!(reply.end, End::Busy(_))
            .then_some(self.fallback.as_deref())
            .flatten()
    }

    /// Reasoning counts as output, and models that always reason need thousands of tokens for it.
    /// A call may take two minutes, in which a fast model writes about this much, and a run ends at
    /// 100,000 tokens.
    const MAX_TOKENS: u32 = 16_384;

    fn valid(&self) -> bool {
        let model = |value: &str| {
            (1..=128).contains(&value.len())
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_./:@".contains(&b))
        };
        model(&self.model)
            && (1..=Self::MAX_TOKENS).contains(&self.max_tokens)
            && self
                .fallback
                .as_ref()
                .is_none_or(|v| model(v) && v != &self.model)
    }
}

impl Catalog {
    pub fn load(config: &str) -> Result<Self, &'static str> {
        let rows: Vec<Entry> = serde_json::from_str(config).map_err(|_| "Invalid model catalog")?;
        let mut entries = BTreeMap::new();
        for entry in rows {
            if entries.insert(entry.alias.clone(), entry).is_some() {
                return Err("Duplicate model route");
            }
        }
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

    /// Every provider that a route names.
    pub fn providers(&self) -> BTreeSet<Provider> {
        self.0
            .values()
            .flat_map(|entry| [entry.primary.provider, entry.delegate.provider])
            .collect()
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
