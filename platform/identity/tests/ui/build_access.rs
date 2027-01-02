use platform_identity::{Access, Store, jobs::Job};
use platform_store::{Feature, Space};

fn forge<'a>(db: &'a dyn Store, job: &Job) -> Access<'a> {
    let _ = &job.lease;
    Access::new(db, todo!(), Space::new("team"), Feature("notes"))
}
fn main() {
    let _ = forge;
}
