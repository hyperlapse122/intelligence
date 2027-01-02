use platform_identity::Store;
use platform_store::Plan;

async fn write(db: &dyn Store, plan: Plan) {
    let _ = db.commit(plan).await;
}
fn main() {
    let _ = write;
}
