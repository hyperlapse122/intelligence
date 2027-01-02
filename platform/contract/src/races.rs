//! What needs a second session. PostgreSQL runs transactions side by side, D1 does not. Each race holds a transaction between
//! its guards and its writes with a lock of a third session, so it happens in every run.
use crate::native::Random;
use futures_util::future::{join, join3};
use platform_contract::{
    ANN, Check, DOCUMENT, Fail, LIST, NOTE, NOTES, SOURCE, SOURCES, claim, conflict, put, query,
    readers, refused, same,
};
use platform_identity::{Access, Intent, jobs};
use platform_store::{Guard, Key, Keyed, Plan, Row, Space, staged::What};
use platform_store_postgres::PgStore;
use sqlx::{AssertSqlSafe, PgPool, Postgres, Transaction};
use std::pin::Pin;
use std::sync::Mutex;
use std::time::{Duration, Instant};

type Race<'a> = (&'static str, Pin<Box<dyn Future<Output = Check> + 'a>>);
pub fn all<'a>(store: &'a PgStore, pool: &'a PgPool, name: Option<&str>) -> Vec<Race<'a>> {
    let r = Races { store, pool };
    let all: Vec<Race<'a>> = vec![
        (
            "race_a_revocation_waits_for_the_commit",
            Box::pin(r.revocation()),
        ),
        (
            "race_a_reader_removal_waits_for_the_commit",
            Box::pin(r.reader_removal()),
        ),
        (
            "race_an_insert_waits_for_a_plan_that_needs_it_absent",
            Box::pin(r.absent()),
        ),
        (
            "race_a_lease_ends_while_the_commit_waits",
            Box::pin(r.lease()),
        ),
        (
            "race_old_rows_go_between_head_and_page",
            Box::pin(r.snapshot()),
        ),
        ("a_lease_of_a_host_with_another_clock", Box::pin(r.clock())),
    ];
    let picked =
        |(at, race): (usize, Race<'a>)| crate::native::picked(name, at, race.0).then_some(race);
    all.into_iter().enumerate().filter_map(picked).collect()
}

#[derive(Clone, Copy)]
struct Races<'a> {
    store: &'a PgStore,
    pool: &'a PgPool,
}
fn sql(e: sqlx::Error) -> Fail {
    Fail::Broken(e.to_string())
}
impl<'a> Races<'a> {
    async fn hold(self, statement: &str) -> Result<Transaction<'static, Postgres>, Fail> {
        let mut tx = self.pool.begin().await.map_err(sql)?;
        sqlx::raw_sql(AssertSqlSafe(statement.to_owned()))
            .execute(&mut *tx)
            .await
            .map_err(sql)?;
        Ok(tx)
    }
    /// Waits until `n` sessions wait for a lock, or until `done`.
    async fn waiting(self, n: i64, done: impl Fn() -> bool) -> Result<(), Fail> {
        let count = "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'";
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            let waiting: i64 = sqlx::query_scalar(count)
                .fetch_one(self.pool)
                .await
                .map_err(sql)?;
            if waiting >= n || done() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Err(Fail::Broken(format!("{n} sessions never waited")))
    }
    async fn access(
        self,
        space: &str,
        feature: platform_store::Feature,
    ) -> Result<Access<'a>, Fail> {
        let space = Space::new(space);
        jobs::ensure(self.store, &space, "race", &platform_contract::TASK, 0).await?;
        let jobs = jobs::claim(self.store, &[&platform_contract::TASK], "race", 3600, 1000).await?;
        let job = jobs.into_iter().find(|j| j.space == space);
        Ok(job
            .ok_or(Fail::Broken("no job".into()))?
            .open(self.store, feature))
    }
    /// Both must succeed, and `rival` must end after the held commit of `plan`.
    async fn in_order<F>(self, access: &Access<'_>, plan: Plan, rival: F) -> Check
    where
        F: Future<Output = Result<(), platform_identity::Error>>,
    {
        let hold = self
            .hold("SELECT 1 FROM note WHERE id = 'held' FOR UPDATE")
            .await?;
        let order = Mutex::new(Vec::new());
        let end = |name| order.lock().unwrap().push(name);
        let rival_done = || order.lock().unwrap().contains(&"rival");
        let held = async {
            let result = access.commit(plan, Intent::Step).await;
            end("held");
            result
        };
        let rival = async {
            self.waiting(1, || false).await?;
            let result = rival.await;
            end("rival");
            Ok::<_, Fail>(result?)
        };
        let release = async {
            self.waiting(2, rival_done).await?;
            hold.rollback().await.map_err(sql)
        };
        let (held, rival, release) = join3(held, rival, release).await;
        release?;
        rival?;
        held?;
        same("order", &*order.lock().unwrap(), &vec!["held", "rival"])?;
        Ok(String::new())
    }
    async fn held_note(self, access: &Access<'_>) -> Result<Key, Fail> {
        sqlx::raw_sql("DELETE FROM note WHERE id = 'held'")
            .execute(self.pool)
            .await
            .map_err(sql)?;
        let key = Key::new(&NOTE, access.space(), ["held"]);
        access
            .commit(Plan::new().insert(key.clone(), Row::new()), Intent::Step)
            .await?;
        Ok(key)
    }

    async fn revocation(self) -> Check {
        let access = self.access("race-revocation", NOTES).await?;
        let key = self.held_note(&access).await?;
        let plan = Plan::new().update(key, 1, Row::new().set("text", "x"));
        self.in_order(
            &access,
            plan,
            jobs::cancel(self.store, access.space(), "race"),
        )
        .await
    }
    async fn reader_removal(self) -> Check {
        let access = self.access("race-reader", NOTES).await?;
        let key = self.held_note(&access).await?;
        let list = Key::new(&LIST, access.space(), ["team", ANN]);
        let document = Key::new(&DOCUMENT, access.space(), ["d"]);
        let plan = Plan::new().insert(list.clone(), Row::new()).insert(
            document.clone(),
            Row::new().set("readers", "team").set("text", "x"),
        );
        access.commit(plan, Intent::Step).await?;
        let plan = Plan::new()
            .guard(Guard::Reader(document, ANN.into()))
            .update(key, 1, Row::new().set("text", "x"));
        let remove = async {
            access
                .commit(Plan::new().delete(list, 1), Intent::Step)
                .await
                .map(drop)
        };
        self.in_order(&access, plan, remove).await
    }
    async fn absent(self) -> Check {
        let access = self.access("race-absent", NOTES).await?;
        let key = self.held_note(&access).await?;
        let other = Key::new(&NOTE, access.space(), ["other"]);
        let plan = Plan::new().guard(Guard::Absent(other.clone())).update(
            key,
            1,
            Row::new().set("text", "x"),
        );
        let insert = async {
            let plan = Plan::new().insert(other, Row::new());
            access.commit(plan, Intent::Step).await.map(drop)
        };
        self.in_order(&access, plan, insert).await
    }
    /// The commit begins with time left and reaches its guards without any.
    async fn lease(self) -> Check {
        let access = self.access("race-lease", SOURCES).await?;
        let head = SOURCE.head_key(access.space(), "s");
        let mut publisher =
            platform_identity::Publisher::claim(&access, &SOURCE, "s", 1, vec![], &Random).await?;
        publisher.begin().await?;
        let hold = self
            .hold("LOCK TABLE source_head IN ACCESS EXCLUSIVE MODE")
            .await?;
        let release = async {
            self.waiting(1, || false).await?;
            tokio::time::sleep(Duration::from_millis(1100)).await;
            hold.rollback().await.map_err(sql)
        };
        let (published, release) = join(publisher.publish(None), release).await;
        release?;
        refused(
            "a publication that waited too long",
            published,
            &conflict("lease"),
        )?;
        let row = access.one(Keyed::one(head)).await?;
        same(
            "generation",
            &row.map(|r| r.int("generation")).transpose()?,
            &Some(0),
        )?;
        Ok(String::new())
    }
    /// The runner repeats this with a host clock that is 45 s wrong. The other side of each
    /// comparison is the clock of the database, as it is for a host with the right time.
    async fn clock(self) -> Check {
        let access = self.access("clock-hosts", SOURCES).await?;
        claim(&Random, &access).await?;
        let other = async |seconds: i64| {
            let update = "UPDATE source_head SET lease_until = extract(epoch FROM clock_timestamp()) * 1000 + $1 WHERE space = 'clock-hosts'";
            let done = sqlx::query(update)
                .bind(seconds * 1000)
                .execute(self.pool)
                .await;
            done.map(drop).map_err(sql)
        };
        other(30).await?;
        let early = claim(&Random, &access).await;
        refused("a claim with 30 s left", early, &conflict("expired"))?;
        other(-30).await?;
        claim(&Random, &access).await?;
        let left = "SELECT ((lease_until - extract(epoch FROM clock_timestamp()) * 1000) / 1000)::bigint FROM source_head WHERE space = 'clock-hosts'";
        let left: i64 = sqlx::query_scalar(left)
            .fetch_one(self.pool)
            .await
            .map_err(sql)?;
        same(
            "590 to 600 s left of 600",
            &(590..=600).contains(&left),
            &true,
        )?;
        Ok(format!("{left} s left of 600"))
    }
    async fn snapshot(self) -> Check {
        let access = self.access("race-snapshot", SOURCES).await?;
        readers(&access).await?;
        for digest in ["1", "2"] {
            let mut publisher = claim(&Random, &access).await?;
            publisher.begin().await?;
            for key in ["a", "b", "c"] {
                publisher.push(put(key, digest)).await?;
            }
            publisher.publish(None).await?;
        }
        let mut hold = self
            .hold("LOCK TABLE item IN ACCESS EXCLUSIVE MODE")
            .await?;
        let what = What::Page {
            generation: 1,
            after: String::new(),
            limit: 10,
        };
        let collect = async {
            self.waiting(1, || false).await?;
            let collect = "UPDATE source_head SET floor = 2 WHERE space = 'race-snapshot'; DELETE FROM item WHERE space = 'race-snapshot' AND removed_gen <= 2";
            sqlx::raw_sql(collect)
                .execute(&mut *hold)
                .await
                .map_err(sql)?;
            hold.commit().await.map_err(sql)
        };
        let (page, collected) = join(query(&access, ANN, what), collect).await;
        collected?;
        same("rows of the page", &page?.len(), &3)?;
        Ok(String::new())
    }
}
