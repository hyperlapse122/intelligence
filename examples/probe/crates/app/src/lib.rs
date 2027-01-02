//! The whole server of the probe. Both hosts call [`App::respond`] and bring a database, a way out
//! to the issuer and to the harness, randomness and the time.
mod note;
mod refusal;
mod router;
mod settings;
mod summary;

pub use router::Visit;
pub use settings::App;

use platform_store::sql::{self, Dialect};

/// The statements that create the database.
pub fn schema(dialect: Dialect) -> String {
    let tables = [note::TASK.tables, &platform_identity::tables::ALL].concat();
    sql::schema(dialect, &tables)
}
