//! Something measured per competitor in a challenge.

use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "measurements")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub challenge_id: i64,
    pub position: i64,
    pub key: String,
    pub name: String,
    pub kind: Kind,
    pub unit: String,
}

/// What a measurement holds, which also decides how its values are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, EnumIter, DeriveActiveEnum)]
#[serde(rename_all = "snake_case")]
#[sea_orm(rs_type = "String", db_type = "Text")]
pub enum Kind {
    /// A number, such as hits or a height.
    #[sea_orm(string_value = "number")]
    Number,
    /// A duration, written `h:mm:ss` or `m:ss` with up to three decimals of a second.
    #[sea_orm(string_value = "time")]
    Time,
    /// `true` or `false`.
    #[sea_orm(string_value = "yes_no")]
    YesNo,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::challenge::Entity",
        from = "Column::ChallengeId",
        to = "super::challenge::Column::Id"
    )]
    Challenge,
}

impl ActiveModelBehavior for ActiveModel {}
