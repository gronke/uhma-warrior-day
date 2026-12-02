//! Points from results, as specified on issue #1.
//!
//! A challenge's points are the sum of its scoring parts, and each part turns the values of one
//! measurement into points by a [`Rule`]. Competitors are participants or teams; team members
//! receive their team's points, and the scoreboard sums each participant's points over an event.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use sea_orm::{DeriveActiveEnum, EnumIter};
use serde::{Deserialize, Serialize};

/// Totals closer than this are equal, so that sums of fractional points can share a place.
const EPSILON: f64 = 1e-9;

/// Which values of a measurement are the better ones.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, EnumIter, DeriveActiveEnum,
)]
#[serde(rename_all = "snake_case")]
#[sea_orm(rs_type = "String", db_type = "Text")]
pub enum Better {
    /// More is better, as with hits or a height.
    #[default]
    #[sea_orm(string_value = "higher")]
    Higher,
    /// Less is better, as with a time.
    #[sea_orm(string_value = "lower")]
    Lower,
}

impl Better {
    /// Orders the better of two values first.
    fn order(self, a: f64, b: f64) -> Ordering {
        match self {
            Better::Higher => b.total_cmp(&a),
            Better::Lower => a.total_cmp(&b),
        }
    }

    /// Whether `value` lies within `limit`: at most the limit when less is better, at least it
    /// otherwise.
    fn within(self, value: f64, limit: f64) -> bool {
        match self {
            Better::Higher => value >= limit,
            Better::Lower => value <= limit,
        }
    }
}

/// How a scoring part turns the values of its measurement into points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rule {
    /// The value times `factor`: hits as entered, one point per item, or points for a yes (1).
    Points { factor: f64 },
    /// The best value receives `max`, and each following distinct value one point less, never
    /// below zero; equal values share a place. With a `limit`, only values within it are placed.
    Placement {
        better: Better,
        max: f64,
        limit: Option<f64>,
    },
    /// `points` for every value within `limit`, such as finishing within a cut-off time.
    Limit {
        better: Better,
        limit: f64,
        points: f64,
    },
}

impl Rule {
    /// The points of every competitor with a value; a competitor without one is left out and
    /// scores nothing.
    pub fn score<C: Ord + Clone>(&self, values: &BTreeMap<C, f64>) -> BTreeMap<C, f64> {
        match *self {
            Rule::Points { factor } => values
                .iter()
                .map(|(competitor, value)| (competitor.clone(), value * factor))
                .collect(),
            Rule::Limit {
                better,
                limit,
                points,
            } => values
                .iter()
                .map(|(competitor, &value)| {
                    let earned = if better.within(value, limit) {
                        points
                    } else {
                        0.0
                    };
                    (competitor.clone(), earned)
                })
                .collect(),
            Rule::Placement { better, max, limit } => {
                let placed = |value: f64| limit.is_none_or(|limit| better.within(value, limit));
                let mut places: Vec<f64> =
                    values.values().copied().filter(|&v| placed(v)).collect();
                places.sort_by(|&a, &b| better.order(a, b));
                places.dedup();
                values
                    .iter()
                    .map(|(competitor, &value)| {
                        let earned = places
                            .iter()
                            .position(|&place| place == value)
                            .filter(|_| placed(value))
                            .map_or(0.0, |place| (max - place as f64).max(0.0));
                        (competitor.clone(), earned)
                    })
                    .collect()
            }
        }
    }
}

/// A challenge's points per competitor: the sum over its parts, each given with the values of
/// its measurement. Competitors appear once they have a value in any part.
pub fn challenge_points<'a, C, I>(parts: I) -> BTreeMap<C, f64>
where
    C: Ord + Clone + 'a,
    I: IntoIterator<Item = (Rule, &'a BTreeMap<C, f64>)>,
{
    let mut points = BTreeMap::new();
    for (rule, values) in parts {
        for (competitor, earned) in rule.score(values) {
            *points.entry(competitor).or_insert(0.0) += earned;
        }
    }
    points
}

/// Hands every member of a team the team's points.
pub fn team_members_points<T, M>(
    points: &BTreeMap<T, f64>,
    members: &BTreeMap<T, Vec<M>>,
) -> BTreeMap<M, f64>
where
    T: Ord,
    M: Ord + Clone,
{
    points
        .iter()
        .filter_map(|(team, &earned)| members.get(team).map(|members| (members, earned)))
        .flat_map(|(members, earned)| members.iter().map(move |member| (member.clone(), earned)))
        .collect()
}

/// A participant's line on the scoreboard.
#[derive(Clone, Debug, PartialEq)]
pub struct Standing<M> {
    /// The place, shared by equal totals: 1, 2, 2, 4.
    pub place: usize,
    pub participant: M,
    /// The points per challenge, in the order the challenges were given.
    pub points: Vec<f64>,
    pub total: f64,
}

/// Ranks `participants` by their total over `challenges`, each given as points per participant;
/// a participant missing from a challenge scores nothing in it. Equal totals share a place and
/// keep the order of `participants`.
pub fn scoreboard<M: Ord + Clone>(
    participants: &[M],
    challenges: &[BTreeMap<M, f64>],
) -> Vec<Standing<M>> {
    let mut standings: Vec<Standing<M>> = participants
        .iter()
        .map(|participant| {
            let points: Vec<f64> = challenges
                .iter()
                .map(|challenge| challenge.get(participant).copied().unwrap_or(0.0))
                .collect();
            Standing {
                place: 0,
                participant: participant.clone(),
                total: points.iter().sum(),
                points,
            }
        })
        .collect();
    // A stable sort on the exact totals; the places below treat totals within EPSILON as equal.
    standings.sort_by(|a, b| b.total.total_cmp(&a.total));
    let totals: Vec<f64> = standings.iter().map(|standing| standing.total).collect();
    for standing in &mut standings {
        standing.place = 1 + totals
            .iter()
            .filter(|&&total| total - standing.total >= EPSILON)
            .count();
    }
    standings
}
