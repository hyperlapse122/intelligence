use crate::{
    Error, Sealed, Store,
    tables::{DEVICE, FLOW, SESSION, WINDOW},
};
use platform_store::{Guard, Key, Op, Plan, Row, Select, Space, StoreError, Table};

static EXPIRING: [(&Table, &str); 4] = [
    (&SESSION, "until"),
    (&DEVICE, "confirm_by"),
    (&FLOW, "until"),
    (&WINDOW, "until"),
];

/// Deletes sessions, registrations, sign-ins and rate windows that are over, at most `limit` of
/// each. Nothing accepts them any more, so this only frees space. Returns how many went.
pub async fn sweep(db: &dyn Store, limit: u32) -> Result<usize, Error> {
    let over = |(table, time): (&'static Table, &'static str)| Select::Over { table, time, limit };
    let found = db.read(EXPIRING.map(over).into()).await?;
    let mut swept = 0;
    for ((table, time), rows) in EXPIRING.into_iter().zip(found) {
        for row in rows {
            let key = key(table, &row)?;
            let mut plan = Plan::new().guard(Guard::Expired(key.clone(), time));
            plan.ops.push(Op::Delete(key, row.version()?));
            match db.commit(Sealed::new(Vec::new(), plan)).await {
                Ok(()) => swept += 1,
                // A window that someone uses again.
                Err(StoreError::Conflict(_)) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(swept)
}
fn key(table: &'static Table, row: &Row) -> Result<Key, StoreError> {
    let space = Space::new(row.text("space")?);
    Ok(Key::new(table, &space, [row.text(table.key[0].name)?]))
}
