use platform_identity::{Access, Error};
use platform_store::{Plan, staged::SetMove};

async fn write(access: &Access<'_>, step: SetMove) -> Result<(), Error> {
    access
        .commit_staged(step.collection, Plan::new(), Some(step))
        .await
}
fn main() {
    let _ = write;
}
