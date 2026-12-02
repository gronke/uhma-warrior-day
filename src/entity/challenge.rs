//! A challenge of an event; description and rules are Markdown.

use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "challenges")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub event_id: i64,
    pub position: i64,
    pub name: String,
    pub description: String,
    pub rules: String,
    pub play: Play,
}

/// Who competes in a challenge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, EnumIter, DeriveActiveEnum)]
#[serde(rename_all = "snake_case")]
#[sea_orm(rs_type = "String", db_type = "Text")]
pub enum Play {
    /// Every participant for themselves.
    #[sea_orm(string_value = "individual")]
    Individual,
    /// The event teams.
    #[sea_orm(string_value = "event_teams")]
    EventTeams,
    /// Teams of this challenge alone.
    #[sea_orm(string_value = "challenge_teams")]
    ChallengeTeams,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::event::Entity",
        from = "Column::EventId",
        to = "super::event::Column::Id"
    )]
    Event,
}

impl ActiveModelBehavior for ActiveModel {}
