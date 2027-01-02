use platform_identity::{Access, Error, Intent, Store, jobs::Job};
use platform_store::{Feature, Plan};

async fn write(db: &dyn Store, job: &Job, plan: Plan) -> Result<(), Error> {
    let access: Access<'_> = job.open(db, Feature("notes"));
    access.commit(plan, Intent::Step).await.map(drop)
}
fn main() {
    let _ = write;
}
