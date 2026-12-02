//! Members, events with their participants, challenges with what they measure and how that scores,
//! teams, and results.
//!
//! The schema is SQL, since it relies on what SQLite alone offers: STRICT tables, partial unique
//! indexes, and a composite key that keeps a scoring part on a measurement of its own challenge.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(include_str!("m0001_events.sql"))
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "DROP TABLE results; DROP TABLE team_members; DROP TABLE teams; \
                 DROP TABLE scoring_parts; DROP TABLE measurements; DROP TABLE challenges; \
                 DROP TABLE participants; DROP TABLE events; DROP TABLE members;",
            )
            .await?;
        Ok(())
    }
}
