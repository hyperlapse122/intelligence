use platform_store::{
    Guard, Plan, Row, Select, StoreError,
    sql::{self, Dialect, Stmt},
    staged::SetMove,
};
use std::pin::Pin;

pub type Io<'a, T> = Pin<Box<dyn Future<Output = Result<T, StoreError>> + Send + 'a>>;
/// One list of rows per select, in the same order.
pub type Rows = Vec<Vec<Row>>;

/// A database adapter.
pub trait Store: Send + Sync {
    /// All selects see one snapshot of the primary database.
    fn read(&self, selects: Vec<Select>) -> Io<'_, Rows>;
    /// All or nothing.
    fn commit(&self, commit: Sealed) -> Io<'_, ()>;
}

/// A plan with the guards of its principal. There is no way to build one outside this crate.
pub struct Sealed {
    access: Vec<Guard>,
    audit: Plan,
    plan: Plan,
    step: Option<SetMove>,
}
impl Sealed {
    pub(crate) fn new(access: Vec<Guard>, plan: Plan) -> Self {
        Self {
            access,
            audit: Plan::new(),
            plan,
            step: None,
        }
    }
    pub(crate) fn with_audit(self, audit: Plan) -> Self {
        Self { audit, ..self }
    }
    pub(crate) fn with_step(self, step: SetMove) -> Self {
        Self {
            step: Some(step),
            ..self
        }
    }
    /// For adapters: the statements to run in one transaction, in order.
    pub fn statements(&self, dialect: Dialect) -> Result<Vec<Stmt>, StoreError> {
        sql::commit(
            dialect,
            &self.access,
            &self.audit,
            &self.plan,
            self.step.as_ref(),
        )
    }
}
