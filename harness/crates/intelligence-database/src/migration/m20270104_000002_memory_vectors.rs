use super::*;

/// Names the model and the width of each vector in the index. What was indexed before is indexed
/// again, because nobody knows its model.
#[derive(DeriveMigrationName)]
pub(super) struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        for change in changes() {
            m.alter_table(change).await?;
        }
        Ok(())
    }
}

#[derive(DeriveIden)]
enum Memory {
    Table,
    Indexed,
    EmbeddingModel,
    EmbeddingWidth,
}

// SQLite changes one column at a time.
pub(super) fn changes() -> [TableAlterStatement; 3] {
    let table = || Table::alter().table(Memory::Table).to_owned();
    [
        table().drop_column(Memory::Indexed).to_owned(),
        table()
            .add_column(ColumnDef::new(Memory::EmbeddingModel).text())
            .to_owned(),
        table()
            .add_column(ColumnDef::new(Memory::EmbeddingWidth).integer())
            .to_owned(),
    ]
}
