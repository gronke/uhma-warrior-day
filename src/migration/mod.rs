//! The schema, migrated whenever the database is opened. sea-orm records the applied migrations
//! in `seaql_migrations`.

use sea_orm_migration::prelude::*;

mod m0001_events;

/// Every migration of the schema, in order.
pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![Box::new(m0001_events::Migration)]
    }
}
