//! Private JSON pipe for the trusted, single-person PostgreSQL runner.
use intelligence::{
    Access, Error, Host, Scope, Sources, Teams, agent,
    life::{AgendaItem, Change, Origin},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Feed {
    path: String,
    key: [u8; 32],
    extract: bool,
    #[serde(default)]
    excluded: Vec<String>,
}

#[derive(Deserialize)]
struct Request {
    person: String,
    token: String,
    snapshot: Value,
    now: u64,
    zone: String,
    feeds: BTreeMap<String, Feed>,
    command: Command,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Propose {
        id: String,
        change: Change,
    },
    Approve {
        id: String,
        change: Change,
    },
    Reject {
        id: String,
    },
    Pending,
    Report {
        weekly: bool,
        #[serde(default)]
        agenda_only: bool,
    },
    Documents,
    Occurrence {
        series: String,
        index: usize,
    },
    Knowledge {
        team: Option<String>,
        denied: Vec<agent::Feature>,
        request: agent::Request,
    },
    Restore,
}

fn row(i: &AgendaItem<'_>) -> Value {
    let origin = match i.origin {
        Origin::Local { series, index } => json!({"series":series,"index":index}),
        Origin::Calendar { source, item } => json!({"source":source,"item":item}),
        Origin::Reminder { id, source, item } => json!({"source":source,"item":item,"reminder":id}),
    };
    json!({"title":i.title,"start":i.start,"end":i.end,"origin":origin})
}

fn execute(req: Request) -> Result<Value, Error> {
    let person = req.person;
    if !req
        .snapshot
        .as_object()
        .is_some_and(|s| s.keys().all(|p| p == &person))
    {
        return Err(Error::Unauthorized);
    }
    let directory = json!({(person.clone()):req.token});
    let mut host = Host::open(&directory.to_string(), &req.snapshot.to_string())?;
    let auth = format!("Bearer {}", req.token);
    let mut session = host.connect(&auth)?;
    let owner = match &req.command {
        Command::Knowledge {
            team: Some(team), ..
        } => format!("team:{team}"),
        _ => format!("person:{person}"),
    };
    let mut sources = Sources::open("{}")?;
    for (name, feed) in &req.feeds {
        sources.set_access(name, &person, Some(Access::Reader))?;
        sources.load_live(name, &owner, feed.path.as_ref(), &feed.key)?;
        sources.exclude_live_documents(name, &feed.excluded)?;
    }
    let result = match req.command {
        Command::Propose { id, change } => {
            session.propose_life(&id, change)?;
            Value::Null
        }
        Command::Approve { id, change } => {
            session.approve_life(&id, &change, req.now)?;
            Value::Null
        }
        Command::Reject { id } => {
            session.reject_life(&id)?;
            Value::Null
        }
        Command::Pending => json!(session.pending_life().collect::<BTreeMap<_, _>>()),
        Command::Occurrence { series, index } => {
            let (item, state) = session.life_occurrence(&series, index)?;
            json!({"item":row(&item),"state":state})
        }
        Command::Knowledge {
            team,
            denied,
            request,
        } => {
            let mut teams = Teams::open("{}")?;
            let scope = if let Some(id) = team.as_deref() {
                teams.set_access(id, &person, Some(Access::Reader))?;
                Scope::Team(id)
            } else {
                Scope::Personal
            };
            let mut agent = host.agent(&auth, &mut teams, scope, &denied)?;
            match agent.run(&sources, request) {
                Ok(result) => json!({"ok":result}),
                Err(error) => json!({"error":format!("{error:?}")}),
            }
        }
        Command::Restore => Value::Null,
        Command::Documents => {
            let mut docs = Vec::new();
            for (source, feed) in &req.feeds {
                if !feed.extract {
                    continue;
                }
                for (generation, item) in session.personal_documents(&sources, source) {
                    docs.push(json!({"source":source,"item":item.id,"generation":generation,"title":item.title,"text":item.text}));
                }
            }
            Value::Array(docs)
        }
        Command::Report {
            weekly,
            agenda_only,
        } => {
            let r = if weekly && agenda_only {
                session.weekly_agenda(&sources, req.now, &req.zone)?
            } else if weekly {
                session.weekly_review(&sources, req.now, &req.zone)?
            } else {
                session.daily_briefing(&sources, req.now, &req.zone)?
            };
            let completed: Vec<_> = r
                .completed
                .iter()
                .map(|(at, i)| {
                    let mut v = row(i);
                    v["completed_at"] = json!(at);
                    v
                })
                .collect();
            json!({"start":r.start,"end":r.end,"truncated":r.truncated,"pending_approvals":r.pending_approvals,
                "agenda":r.agenda.iter().map(row).collect::<Vec<_>>(),"overdue":r.overdue.iter().map(row).collect::<Vec<_>>(),"completed":completed})
        }
    };
    let snapshot: Value = serde_json::from_str(&host.snapshot().map_err(|_| Error::Invalid)?)
        .map_err(|_| Error::Invalid)?;
    Ok(json!({"snapshot":snapshot,"result":result,"document_exclusions":true}))
}

fn main() -> Result<(), Error> {
    let request = serde_json::from_reader(std::io::stdin().lock()).map_err(|_| Error::Invalid)?;
    serde_json::to_writer(std::io::stdout().lock(), &execute(request)?).map_err(|_| Error::Invalid)
}
