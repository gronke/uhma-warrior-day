//! A scoring part of a challenge: a rule on the values of one of its measurements.
//!
//! `points` is the factor of a points part, the maximum of a placement and what a limit awards;
//! `limit_value` is required by a limit and optional for a placement.

use sea_orm::entity::prelude::*;

use crate::scoring::Better;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "scoring_parts")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub challenge_id: i64,
    pub measurement_id: i64,
    pub position: i64,
    pub rule: Rule,
    pub better: Better,
    pub points: f64,
    pub limit_value: Option<f64>,
}

/// Which rule a part applies; see [`crate::scoring::Rule`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "Text")]
pub enum Rule {
    #[sea_orm(string_value = "points")]
    Points,
    #[sea_orm(string_value = "placement")]
    Placement,
    #[sea_orm(string_value = "limit")]
    Limit,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::measurement::Entity",
        from = "Column::MeasurementId",
        to = "super::measurement::Column::Id"
    )]
    Measurement,
}

impl ActiveModelBehavior for ActiveModel {}
