use crate::races;
use platform_contract::{Case, Check, Fail, World, benches, cases, find, guards_without, schema};
use platform_store::sql::Dialect;
use platform_store_postgres::PgStore;
use platform_vault::{Entropy, VaultError};
use sqlx::{AssertSqlSafe, PgPool, postgres::PgPoolOptions};
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const USAGE: &str = "usage: platform-contract postgres <url> [cases [pick] | bench [pick] | kill]
       platform-contract d1 <url> [cases [pick] | bench [pick] | kill <process group> | recover]
A pick is a part of a name, or `1/3` for the first of three parts.";

pub struct Random;
impl Entropy for Random {
    fn fill(&self, out: &mut [u8]) -> Result<(), VaultError> {
        getrandom::fill(out).map_err(|_| VaultError::Random)
    }
}
fn since_1970() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}
fn pause(ms: u32) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(tokio::time::sleep(Duration::from_millis(ms.into())))
}

/// `run.sh` starts seven runners and one child at the same time, and PostgreSQL takes 97 clients.
/// With 8 connections for the store, 2 for the runner and 1 for the server each has at most 11.
async fn connect(url: &str, connections: u32) -> Result<PgPool, String> {
    PgPoolOptions::new()
        .max_connections(connections)
        .connect(url)
        .await
        .map_err(|e| e.to_string())
}

/// A database that runs cases.
pub enum Target {
    Postgres {
        url: String,
        store: PgStore,
        pool: PgPool,
    },
    D1 {
        url: String,
        key: String,
        http: reqwest::Client,
    },
}
impl Target {
    async fn postgres(url: &str) -> Result<Self, String> {
        Ok(Self::Postgres {
            url: url.into(),
            store: PgStore::connect(url, 8).await.map_err(|e| e.to_string())?,
            pool: connect(url, 2).await?,
        })
    }
    fn d1(url: &str) -> Result<Self, String> {
        Ok(Self::D1 {
            url: url.trim_end_matches('/').into(),
            key: std::env::var("CONTRACT_KEY").map_err(|_| "set CONTRACT_KEY")?,
            http: reqwest::Client::new(),
        })
    }
    pub async fn run(&self, case: &Case, run: &str) -> Check {
        match self {
            Self::Postgres { store, .. } => {
                let start = Instant::now();
                let now_ms = move || i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX);
                let world = World {
                    store,
                    entropy: &Random,
                    pause: &pause,
                    now_ms: &now_ms,
                    run: run.into(),
                };
                (case.run)(&world).await
            }
            Self::D1 { .. } => {
                let text = self.post(&format!("run/{}/{run}", case.name)).await;
                let text = text.map_err(Fail::Broken)?;
                match text.split_once(' ') {
                    Some(("ok", note)) => Ok(note.into()),
                    Some(("violation", why)) => Err(Fail::Violation(why.into())),
                    _ => Err(Fail::Broken(text)),
                }
            }
        }
    }
    async fn post(&self, path: &str) -> Result<String, String> {
        let Self::D1 { url, key, http } = self else {
            return Err("only D1 has a host".into());
        };
        let request = http
            .post(format!("{url}/{path}"))
            .header("x-contract-key", key);
        let reply = request
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        let status = reply.status();
        let text = reply
            .text()
            .await
            .map_err(|e| e.without_url().to_string())?;
        if status.is_success() {
            Ok(text)
        } else {
            Err(format!("{status}: {text}"))
        }
    }
    /// `None` puts every guard back.
    async fn remove_guard(&self, guard: Option<&str>) -> Result<(), String> {
        match self {
            Self::Postgres { pool, .. } => {
                for sql in guards_without(Dialect::Postgres, guard) {
                    let done = sqlx::raw_sql(AssertSqlSafe(sql)).execute(pool).await;
                    done.map_err(|e| e.to_string())?;
                }
                Ok(())
            }
            Self::D1 { .. } => self
                .post(&format!("guards/{}", guard.unwrap_or("all")))
                .await
                .map(drop),
        }
    }
}

#[derive(Default)]
struct Score {
    ran: usize,
    failed: usize,
}
impl Score {
    fn add(&mut self, ok: bool, line: &str) {
        self.ran += 1;
        self.failed += usize::from(!ok);
        println!("{} {line}", if ok { "ok  " } else { "FAIL" });
    }
    async fn case(&mut self, target: &Target, case: &Case) {
        let start = Instant::now();
        let result = target
            .run(case, &format!("{}", since_1970().as_nanos()))
            .await;
        let took = start.elapsed().as_millis();
        match result {
            Ok(note) => self.add(true, &format!("{} ({took} ms) {note}", case.name)),
            Err(why) => self.add(false, &format!("{} ({took} ms) {why:?}", case.name)),
        }
    }
    /// The case has to notice that the guard is gone.
    async fn control(&mut self, target: &Target, case: &Case, guard: &str) -> Result<(), String> {
        target.remove_guard(Some(guard)).await?;
        let result = target
            .run(case, &format!("{}", since_1970().as_nanos()))
            .await;
        target.remove_guard(None).await?;
        let caught = matches!(result, Err(Fail::Violation(_)));
        self.add(
            caught,
            &format!("control: {} without `{guard}`: {result:?}", case.name),
        );
        Ok(())
    }
}

/// Independent parts can run at the same time, each with its own database.
pub fn picked(pick: Option<&str>, at: usize, name: &str) -> bool {
    let Some(pick) = pick else { return true };
    let number = |text: &str| text.parse::<usize>().ok().filter(|n| *n > 0);
    match pick.split_once('/').map(|(n, of)| (number(n), number(of))) {
        Some((Some(n), Some(of))) => at % of + 1 == n,
        _ => name.contains(pick),
    }
}

async fn selected(target: &Target, all: Vec<Case>, name: Option<&str>) -> Result<Score, String> {
    let mut score = Score::default();
    let all: Vec<_> = (0..)
        .zip(all)
        .filter(|(at, case)| picked(name, *at, case.name))
        .map(|(_, case)| case)
        .collect();
    for case in &all {
        score.case(target, case).await;
    }
    for case in &all {
        for guard in case.controls {
            score.control(target, case, guard).await?;
        }
    }
    if let Target::Postgres { store, pool, .. } = target {
        for (race, check) in races::all(store, pool, name) {
            match check.await {
                Ok(note) => score.add(true, &format!("{race} {note}")),
                Err(why) => score.add(false, &format!("{race} {why:?}")),
            }
        }
    }
    Ok(score)
}

/// Waits until the other process has staged something, kills it, and recovers.
async fn kill(target: &Target, process: Option<&str>) -> Result<Score, String> {
    let (stage, look) = (find("stage_until_killed"), find("staged_when_killed"));
    let (stage, look) = stage.zip(look).ok_or("a case is missing")?;
    let mut child = None;
    if let Target::Postgres { url, .. } = target {
        let this = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut command = tokio::process::Command::new(this);
        command.args(["postgres-child", url]).kill_on_drop(true);
        child = Some(command.spawn().map_err(|e| e.to_string())?);
    }
    let mut score = Score::default();
    let seen = async {
        let started = Instant::now();
        loop {
            match target.run(&look, "x").await {
                Ok(note) => return Ok(note),
                Err(why) if started.elapsed() > Duration::from_secs(30) => {
                    return Err(format!("{why:?}"));
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    };
    let note = if let Some(child) = &mut child {
        let note = seen.await?;
        child.kill().await.map_err(|e| e.to_string())?;
        note
    } else {
        tokio::select! {
            ended = target.run(&stage, "x") => return Err(format!("the publisher ended: {ended:?}")),
            note = seen => note?,
        }
    };
    if let Some(group) = process {
        let killed = tokio::process::Command::new("kill")
            .args(["-KILL", "--", &format!("-{group}")])
            .status()
            .await;
        if !killed.is_ok_and(|s| s.success()) {
            return Err("could not kill the host".into());
        }
    }
    score.add(true, &format!("killed after {note}"));
    Ok(score)
}
async fn recover(target: &Target, score: &mut Score) -> Result<(), String> {
    score
        .case(
            target,
            &find("recover_after_the_kill").ok_or("a case is missing")?,
        )
        .await;
    Ok(())
}

/// A new database on the same server, so a run never touches another one.
async fn with_database<T>(
    url: &str,
    work: impl AsyncFnOnce(Target) -> Result<T, String>,
) -> Result<T, String> {
    let text = |e: sqlx::Error| e.to_string();
    let admin = connect(url, 1).await?;
    let name = format!("contract_{}", since_1970().as_nanos());
    let run = async |sql: String| {
        sqlx::raw_sql(AssertSqlSafe(sql))
            .execute(&admin)
            .await
            .map_err(text)
    };
    run(format!("CREATE DATABASE {name}")).await?;
    let (server, _) = url.rsplit_once('/').ok_or("the url names no database")?;
    let result = async {
        let target = Target::postgres(&format!("{server}/{name}")).await?;
        if let Target::Postgres { pool, .. } = &target {
            for sql in schema(Dialect::Postgres) {
                sqlx::raw_sql(AssertSqlSafe(sql))
                    .execute(pool)
                    .await
                    .map_err(text)?;
            }
        }
        work(target).await
    }
    .await;
    run(format!("DROP DATABASE {name} WITH (FORCE)")).await?;
    result
}

async fn start(args: &[&str]) -> Result<Score, String> {
    match args {
        ["postgres", url, rest @ ..] => {
            with_database(url, async |target| match rest {
                [] | ["cases"] => selected(&target, cases(), None).await,
                ["cases", name] => selected(&target, cases(), Some(name)).await,
                ["bench"] => selected(&target, benches(), Some("bench")).await,
                ["bench", name] => selected(&target, benches(), Some(name)).await,
                ["kill"] => {
                    let mut score = kill(&target, None).await?;
                    recover(&target, &mut score).await?;
                    Ok(score)
                }
                _ => Err(USAGE.into()),
            })
            .await
        }
        ["postgres-child", url] => {
            let case = find("stage_until_killed").ok_or("a case is missing")?;
            Err(format!(
                "{:?}",
                Target::postgres(url).await?.run(&case, "x").await
            ))
        }
        ["d1", url, rest @ ..] => {
            let target = Target::d1(url)?;
            match rest {
                [] | ["cases"] => selected(&target, cases(), None).await,
                ["cases", name] => selected(&target, cases(), Some(name)).await,
                ["bench"] => selected(&target, benches(), None).await,
                ["bench", name] => selected(&target, benches(), Some(name)).await,
                ["kill", group] => kill(&target, Some(group)).await,
                ["recover"] => {
                    let mut score = Score::default();
                    recover(&target, &mut score).await?;
                    Ok(score)
                }
                _ => Err(USAGE.into()),
            }
        }
        _ => Err(USAGE.into()),
    }
}
pub async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match start(&args).await {
        // A filter that matches nothing is a mistake, not a success.
        Ok(Score { ran: 0, .. }) => {
            println!("FAIL nothing ran");
            ExitCode::FAILURE
        }
        Ok(score) => {
            println!("{} checks, {} failed", score.ran, score.failed);
            u8::from(score.failed > 0).into()
        }
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
