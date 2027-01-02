use super::*;

/// Lets the run service store memory without an embedding.
#[derive(DeriveMigrationName)]
pub(super) struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.get_connection()
            .execute_unprepared(
                "ALTER TABLE intelligence_memory
                 ALTER COLUMN embedding_model DROP NOT NULL,
                 ALTER COLUMN embedding DROP NOT NULL",
            )
            .await?;
        Ok(())
    }
}
