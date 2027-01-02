use platform_identity::{Sealed, Store};
use platform_store::Plan;

async fn write(db: &dyn Store, plan: Plan) {
    let _ = db.commit(Sealed { access: Vec::new(), plan }).await;
}
fn main() {
    let _ = write;
}
