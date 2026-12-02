//! The JSON document of an event, for export and import (issue #17).
//!
//! A document holds the event's details, its challenges with what they measure and how that
//! scores, its teams, its participants and their results. Members are named by username: an
//! import refuses unknown members, makes the named ones confirmed participants, and creates the
//! whole event or nothing.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, DatabaseTransaction, DbErr, EntityTrait,
    Order, QueryFilter, QueryOrder, Set, SqlErr, TransactionTrait,
};
use serde::{Deserialize, Serialize, Serializer};
use time::macros::format_description;

pub use crate::entity::challenge::Play;
pub use crate::entity::measurement::Kind;
use crate::entity::{
    challenge, event, measurement, member, participant, result, scoring_part, team, team_member,
};
use crate::scoring::{Better, Rule};

/// The `format` every document names.
pub const FORMAT: &str = "uhma-event";
/// The version of the format this build reads and writes.
pub const VERSION: u32 = 1;

/// An event with everything that belongs to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    /// Always [`FORMAT`].
    pub format: String,
    /// Always [`VERSION`] for documents this build reads.
    pub version: u32,
    pub event: Event,
    /// The usernames of the members taking part.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub participants: Vec<String>,
    /// The event teams, which play across challenges.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub teams: Vec<Team>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub challenges: Vec<Challenge>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    /// Lowercase letters, digits and hyphens, unique among events.
    pub slug: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub location: String,
    /// The first day, `YYYY-MM-DD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts_on: Option<String>,
    /// The last day, `YYYY-MM-DD`; it needs the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_on: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Team {
    pub name: String,
    /// The usernames of its members, all of them participants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Challenge {
    pub name: String,
    /// Markdown.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Markdown.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rules: String,
    pub play: Play,
    /// The challenge's own teams, when it is played in challenge teams.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub teams: Vec<Team>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measurements: Vec<Measurement>,
    /// The parts whose points add up to the challenge's points.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scoring: Vec<Part>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<Entry>,
}

/// Something measured per competitor in a challenge.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measurement {
    /// Names the measurement within its challenge, for the scoring parts and the results.
    pub key: String,
    pub name: String,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
}

/// A scoring part: a [`Rule`] on the values of one measurement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "rule", rename_all = "snake_case", deny_unknown_fields)]
pub enum Part {
    /// The value times `factor`.
    Points {
        measurement: String,
        #[serde(default = "one", serialize_with = "number")]
        factor: f64,
    },
    /// `max` for the best value, one point less for each following distinct value.
    Placement {
        measurement: String,
        #[serde(default)]
        better: Better,
        #[serde(serialize_with = "number")]
        max: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<Value>,
    },
    /// `points` for every value within `limit`.
    Limit {
        measurement: String,
        #[serde(default)]
        better: Better,
        limit: Value,
        #[serde(serialize_with = "number")]
        points: f64,
    },
}

/// The values of one competitor in a challenge: a participant in `member`, or, where teams
/// play, a team in `team`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    /// The values by measurement key.
    pub values: BTreeMap<String, Value>,
}

/// A value as a document writes it: yes or no, a number, or a time.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Value {
    YesNo(bool),
    Number(f64),
    Time(String),
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Value::YesNo(yes) => serializer.serialize_bool(*yes),
            Value::Number(value) => number(value, serializer),
            Value::Time(text) => serializer.serialize_str(text),
        }
    }
}

impl Value {
    /// The number stored for this value in a measurement of `kind`: seconds for a time, 1 and 0
    /// for yes and no.
    pub fn to_stored(&self, kind: Kind) -> Result<f64, String> {
        match (kind, self) {
            (Kind::Number, Value::Number(value)) if value.is_finite() => Ok(*value),
            (Kind::Time, Value::Time(text)) => {
                parse_time(text).ok_or_else(|| format!("{text:?} is no time like \"1:02:03\""))
            }
            (Kind::YesNo, Value::YesNo(yes)) => Ok(if *yes { 1.0 } else { 0.0 }),
            (Kind::Number, _) => Err("expected a number".to_owned()),
            (Kind::Time, _) => Err("expected a time like \"1:02:03\"".to_owned()),
            (Kind::YesNo, _) => Err("expected true or false".to_owned()),
        }
    }

    /// The value of a measurement of `kind` for a stored number.
    pub fn from_stored(stored: f64, kind: Kind) -> Value {
        match kind {
            Kind::Number => Value::Number(stored),
            Kind::Time => Value::Time(format_time(stored)),
            Kind::YesNo => Value::YesNo(stored != 0.0),
        }
    }
}

impl Part {
    /// The key of the measurement this part scores.
    pub fn measurement(&self) -> &str {
        match self {
            Part::Points { measurement, .. }
            | Part::Placement { measurement, .. }
            | Part::Limit { measurement, .. } => measurement,
        }
    }

    /// The scoring rule of this part on a measurement of `kind`, with limits as stored numbers.
    pub fn to_rule(&self, kind: Kind) -> Result<Rule, String> {
        match self {
            Part::Points { factor, .. } => {
                if kind == Kind::Time {
                    return Err("a points part needs a number or a yes/no measurement".to_owned());
                }
                Ok(Rule::Points {
                    factor: finite(*factor, "factor")?,
                })
            }
            Part::Placement {
                better, max, limit, ..
            } => {
                let max = finite(*max, "max")?;
                if max < 0.0 {
                    return Err("max: must not be negative".to_owned());
                }
                let limit = match limit {
                    Some(limit) => Some(
                        limit
                            .to_stored(kind)
                            .map_err(|problem| format!("limit: {problem}"))?,
                    ),
                    None => None,
                };
                Ok(Rule::Placement {
                    better: *better,
                    max,
                    limit,
                })
            }
            Part::Limit {
                better,
                limit,
                points,
                ..
            } => Ok(Rule::Limit {
                better: *better,
                limit: limit
                    .to_stored(kind)
                    .map_err(|problem| format!("limit: {problem}"))?,
                points: finite(*points, "points")?,
            }),
        }
    }

    /// The part of `rule` on the measurement `key` of `kind`.
    pub fn from_rule(key: String, kind: Kind, rule: Rule) -> Part {
        match rule {
            Rule::Points { factor } => Part::Points {
                measurement: key,
                factor,
            },
            Rule::Placement { better, max, limit } => Part::Placement {
                measurement: key,
                better,
                max,
                limit: limit.map(|limit| Value::from_stored(limit, kind)),
            },
            Rule::Limit {
                better,
                limit,
                points,
            } => Part::Limit {
                measurement: key,
                better,
                limit: Value::from_stored(limit, kind),
                points,
            },
        }
    }
}

/// Why an export or an import failed.
#[derive(Debug)]
pub enum Error {
    /// The text is no event document: invalid JSON, or a field missing, unknown or of the wrong
    /// type.
    Syntax(serde_json::Error),
    /// The document breaks rules of the format; every problem found, each naming its place.
    Invalid(Vec<String>),
    /// No event has the slug.
    NotFound(String),
    Database(DbErr),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Syntax(error) => write!(f, "not an event document: {error}"),
            Error::Invalid(problems) => {
                write!(f, "the document has {} problem(s):", problems.len())?;
                for problem in problems {
                    write!(f, "\n  {problem}")?;
                }
                Ok(())
            }
            Error::NotFound(slug) => write!(f, "no event has the slug {slug:?}"),
            Error::Database(error) => write!(f, "database: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Syntax(error) => Some(error),
            Error::Database(error) => Some(error),
            Error::Invalid(_) | Error::NotFound(_) => None,
        }
    }
}

impl From<DbErr> for Error {
    fn from(error: DbErr) -> Self {
        Error::Database(error)
    }
}

/// Reads a document from JSON text.
pub fn from_json(json: &str) -> Result<Document, Error> {
    serde_json::from_str(json).map_err(Error::Syntax)
}

/// Writes a document as indented JSON, with a final line break.
pub fn to_json(document: &Document) -> String {
    let mut json = serde_json::to_string_pretty(document).expect("documents serialize to JSON");
    json.push('\n');
    json
}

/// Creates the event of `document`, with the named members as its confirmed participants.
///
/// Every check runs before anything is written, and all writes share one transaction, so the
/// event is created completely or not at all.
pub async fn import(db: &DatabaseConnection, document: &Document) -> Result<(), Error> {
    let txn = db.begin().await?;
    let members: HashMap<String, i64> = member::Entity::find()
        .all(&txn)
        .await?
        .into_iter()
        .map(|member| (member.username, member.id))
        .collect();
    let event = &document.event;
    let slug_taken = event::Entity::find()
        .filter(event::Column::Slug.eq(event.slug.as_str()))
        .one(&txn)
        .await?
        .is_some();
    let problems = validate(document, &members, slug_taken);
    if !problems.is_empty() {
        return Err(Error::Invalid(problems));
    }

    let inserted = event::ActiveModel {
        slug: Set(event.slug.clone()),
        name: Set(event.name.clone()),
        description: Set(event.description.clone()),
        location: Set(event.location.clone()),
        starts_on: Set(event.starts_on.clone()),
        ends_on: Set(event.ends_on.clone()),
        ..Default::default()
    }
    .insert(&txn)
    .await;
    let event_id = match inserted {
        Ok(model) => model.id,
        // Another import took the slug since the check above.
        Err(error) if matches!(error.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
            return Err(Error::Invalid(vec![format!(
                "event.slug: an event with the slug {:?} exists",
                event.slug
            )]));
        }
        Err(error) => return Err(error.into()),
    };
    for username in &document.participants {
        participant::Entity::insert(participant::ActiveModel {
            event_id: Set(event_id),
            member_id: Set(members[username]),
            status: Set(participant::Status::Confirmed),
        })
        .exec_without_returning(&txn)
        .await?;
    }
    let event_teams = insert_teams(&txn, event_id, None, &document.teams, &members).await?;

    for (position, challenge) in (0_i64..).zip(&document.challenges) {
        let challenge_id = challenge::ActiveModel {
            event_id: Set(event_id),
            position: Set(position),
            name: Set(challenge.name.clone()),
            description: Set(challenge.description.clone()),
            rules: Set(challenge.rules.clone()),
            play: Set(challenge.play),
            ..Default::default()
        }
        .insert(&txn)
        .await?
        .id;

        let mut measurements: HashMap<&str, (i64, Kind)> = HashMap::new();
        for (position, measurement) in (0_i64..).zip(&challenge.measurements) {
            let id = measurement::ActiveModel {
                challenge_id: Set(challenge_id),
                position: Set(position),
                key: Set(measurement.key.clone()),
                name: Set(measurement.name.clone()),
                kind: Set(measurement.kind),
                unit: Set(measurement.unit.clone()),
                ..Default::default()
            }
            .insert(&txn)
            .await?
            .id;
            measurements.insert(measurement.key.as_str(), (id, measurement.kind));
        }

        for (position, part) in (0_i64..).zip(&challenge.scoring) {
            let (measurement_id, kind) = measurements[part.measurement()];
            let (rule, better, points, limit_value) = match part
                .to_rule(kind)
                .expect("validated scoring parts have rules")
            {
                Rule::Points { factor } => {
                    (scoring_part::Rule::Points, Better::Higher, factor, None)
                }
                Rule::Placement { better, max, limit } => {
                    (scoring_part::Rule::Placement, better, max, limit)
                }
                Rule::Limit {
                    better,
                    limit,
                    points,
                } => (scoring_part::Rule::Limit, better, points, Some(limit)),
            };
            scoring_part::ActiveModel {
                challenge_id: Set(challenge_id),
                measurement_id: Set(measurement_id),
                position: Set(position),
                rule: Set(rule),
                better: Set(better),
                points: Set(points),
                limit_value: Set(limit_value),
                ..Default::default()
            }
            .insert(&txn)
            .await?;
        }

        let challenge_teams = insert_teams(
            &txn,
            event_id,
            Some(challenge_id),
            &challenge.teams,
            &members,
        )
        .await?;
        let teams = match challenge.play {
            Play::EventTeams => &event_teams,
            Play::Individual | Play::ChallengeTeams => &challenge_teams,
        };
        for entry in &challenge.results {
            let member_id = entry.member.as_ref().map(|member| members[member]);
            let team_id = entry.team.as_ref().map(|team| teams[team]);
            for (key, value) in &entry.values {
                let (measurement_id, kind) = measurements[key.as_str()];
                result::ActiveModel {
                    measurement_id: Set(measurement_id),
                    member_id: Set(member_id),
                    team_id: Set(team_id),
                    value: Set(value.to_stored(kind).expect("validated values convert")),
                    ..Default::default()
                }
                .insert(&txn)
                .await?;
            }
        }
    }

    txn.commit().await?;
    Ok(())
}

/// Inserts the teams of an event (`challenge_id` none) or of a challenge, and answers their ids
/// by name.
async fn insert_teams(
    txn: &DatabaseTransaction,
    event_id: i64,
    challenge_id: Option<i64>,
    teams: &[Team],
    members: &HashMap<String, i64>,
) -> Result<HashMap<String, i64>, DbErr> {
    let mut ids = HashMap::new();
    for team in teams {
        let team_id = team::ActiveModel {
            event_id: Set(event_id),
            challenge_id: Set(challenge_id),
            name: Set(team.name.clone()),
            ..Default::default()
        }
        .insert(txn)
        .await?
        .id;
        for username in &team.members {
            team_member::Entity::insert(team_member::ActiveModel {
                team_id: Set(team_id),
                member_id: Set(members[username]),
            })
            .exec_without_returning(txn)
            .await?;
        }
        ids.insert(team.name.clone(), team_id);
    }
    Ok(ids)
}

/// The document of the event with `slug`; its confirmed participants are the participants.
///
/// The reads share one transaction, so the document shows a single state of the event.
pub async fn export(db: &DatabaseConnection, slug: &str) -> Result<Document, Error> {
    let txn = db.begin().await?;
    let Some(event) = event::Entity::find()
        .filter(event::Column::Slug.eq(slug))
        .one(&txn)
        .await?
    else {
        return Err(Error::NotFound(slug.to_owned()));
    };
    let usernames: HashMap<i64, String> = member::Entity::find()
        .all(&txn)
        .await?
        .into_iter()
        .map(|member| (member.id, member.username))
        .collect();
    let team_names: HashMap<i64, String> = team::Entity::find()
        .filter(team::Column::EventId.eq(event.id))
        .all(&txn)
        .await?
        .into_iter()
        .map(|team| (team.id, team.name))
        .collect();
    // Rows of the tables without an id of their own come in the order they were written.
    let participants = participant::Entity::find()
        .filter(participant::Column::EventId.eq(event.id))
        .filter(participant::Column::Status.eq(participant::Status::Confirmed))
        .order_by(Expr::cust("rowid"), Order::Asc)
        .all(&txn)
        .await?
        .into_iter()
        .map(|participant| usernames[&participant.member_id].clone())
        .collect();
    let teams = select_teams(&txn, event.id, None, &usernames).await?;

    let rows = challenge::Entity::find()
        .filter(challenge::Column::EventId.eq(event.id))
        .order_by_asc(challenge::Column::Position)
        .all(&txn)
        .await?;
    let mut challenges = Vec::with_capacity(rows.len());
    for row in rows {
        let measurement_rows = measurement::Entity::find()
            .filter(measurement::Column::ChallengeId.eq(row.id))
            .order_by_asc(measurement::Column::Position)
            .all(&txn)
            .await?;
        let by_id: HashMap<i64, &measurement::Model> = measurement_rows
            .iter()
            .map(|measurement| (measurement.id, measurement))
            .collect();

        let part_rows = scoring_part::Entity::find()
            .filter(scoring_part::Column::ChallengeId.eq(row.id))
            .order_by_asc(scoring_part::Column::Position)
            .all(&txn)
            .await?;
        let mut scoring = Vec::with_capacity(part_rows.len());
        for part in part_rows {
            let measurement = by_id[&part.measurement_id];
            let rule = match (part.rule, part.limit_value) {
                (scoring_part::Rule::Points, _) => Rule::Points {
                    factor: part.points,
                },
                (scoring_part::Rule::Placement, limit) => Rule::Placement {
                    better: part.better,
                    max: part.points,
                    limit,
                },
                (scoring_part::Rule::Limit, Some(limit)) => Rule::Limit {
                    better: part.better,
                    limit,
                    points: part.points,
                },
                (scoring_part::Rule::Limit, None) => {
                    return Err(Error::Database(DbErr::Custom(format!(
                        "the stored limit part {} has no limit",
                        part.id
                    ))));
                }
            };
            scoring.push(Part::from_rule(
                measurement.key.clone(),
                measurement.kind,
                rule,
            ));
        }

        let result_rows = result::Entity::find()
            .filter(result::Column::MeasurementId.is_in(by_id.keys().copied()))
            .order_by_asc(result::Column::Id)
            .all(&txn)
            .await?;
        // Entries in the order their first value was stored, which is the order of the import.
        let mut results: Vec<Entry> = Vec::new();
        for stored in result_rows {
            let measurement = by_id[&stored.measurement_id];
            let member = stored.member_id.map(|id| usernames[&id].clone());
            let team = stored.team_id.map(|id| team_names[&id].clone());
            let index = match results
                .iter()
                .position(|entry| entry.member == member && entry.team == team)
            {
                Some(index) => index,
                None => {
                    results.push(Entry {
                        member,
                        team,
                        values: BTreeMap::new(),
                    });
                    results.len() - 1
                }
            };
            results[index].values.insert(
                measurement.key.clone(),
                Value::from_stored(stored.value, measurement.kind),
            );
        }

        challenges.push(Challenge {
            name: row.name,
            description: row.description,
            rules: row.rules,
            play: row.play,
            teams: select_teams(&txn, event.id, Some(row.id), &usernames).await?,
            measurements: measurement_rows
                .iter()
                .map(|measurement| Measurement {
                    key: measurement.key.clone(),
                    name: measurement.name.clone(),
                    kind: measurement.kind,
                    unit: measurement.unit.clone(),
                })
                .collect(),
            scoring,
            results,
        });
    }
    txn.commit().await?;

    Ok(Document {
        format: FORMAT.to_owned(),
        version: VERSION,
        event: Event {
            slug: event.slug,
            name: event.name,
            description: event.description,
            location: event.location,
            starts_on: event.starts_on,
            ends_on: event.ends_on,
        },
        participants,
        teams,
        challenges,
    })
}

/// The teams of an event (`challenge_id` none) or of a challenge, in the order they were
/// created, with their members' usernames.
async fn select_teams(
    txn: &DatabaseTransaction,
    event_id: i64,
    challenge_id: Option<i64>,
    usernames: &HashMap<i64, String>,
) -> Result<Vec<Team>, DbErr> {
    let of_challenge = match challenge_id {
        Some(id) => team::Column::ChallengeId.eq(id),
        None => team::Column::ChallengeId.is_null(),
    };
    let rows = team::Entity::find()
        .filter(team::Column::EventId.eq(event_id))
        .filter(of_challenge)
        .order_by_asc(team::Column::Id)
        .all(txn)
        .await?;
    let mut teams = Vec::with_capacity(rows.len());
    for row in rows {
        let members = team_member::Entity::find()
            .filter(team_member::Column::TeamId.eq(row.id))
            .order_by(Expr::cust("rowid"), Order::Asc)
            .all(txn)
            .await?
            .into_iter()
            .map(|member| usernames[&member.member_id].clone())
            .collect();
        teams.push(Team {
            name: row.name,
            members,
        });
    }
    Ok(teams)
}

/// Every problem of `document` against the format's rules, given the existing members by
/// username and whether its slug is taken; each problem names its place in the document.
fn validate(document: &Document, members: &HashMap<String, i64>, slug_taken: bool) -> Vec<String> {
    let mut problems = Vec::new();
    if document.format != FORMAT {
        problems.push(format!(
            "format: expected {FORMAT:?}, found {:?}",
            document.format
        ));
    }
    if document.version != VERSION {
        problems.push(format!(
            "version: expected {VERSION}, found {}",
            document.version
        ));
    }
    if !problems.is_empty() {
        // The rest of another format or version means something else.
        return problems;
    }

    let event = &document.event;
    if !is_slug(&event.slug) {
        problems.push(format!(
            "event.slug: {:?} is not lowercase letters, digits and inner hyphens",
            event.slug
        ));
    } else if slug_taken {
        problems.push(format!(
            "event.slug: an event with the slug {:?} exists",
            event.slug
        ));
    }
    if event.name.trim().is_empty() {
        problems.push("event.name: must not be empty".to_owned());
    }
    let starts = event.starts_on.as_deref().map(parse_date);
    let ends = event.ends_on.as_deref().map(parse_date);
    if let Some(None) = starts {
        problems.push("event.starts_on: expected a date like \"2030-06-15\"".to_owned());
    }
    match (starts, ends) {
        (_, Some(None)) => {
            problems.push("event.ends_on: expected a date like \"2030-06-15\"".to_owned());
        }
        (None, Some(Some(_))) => {
            problems.push("event.ends_on: needs starts_on".to_owned());
        }
        (Some(Some(starts)), Some(Some(ends))) if ends < starts => {
            problems.push("event.ends_on: lies before starts_on".to_owned());
        }
        _ => {}
    }

    let mut participants: BTreeSet<&str> = BTreeSet::new();
    for (i, username) in document.participants.iter().enumerate() {
        if !members.contains_key(username) {
            problems.push(format!("participants[{i}]: unknown member {username:?}"));
        }
        if !participants.insert(username.as_str()) {
            problems.push(format!("participants[{i}]: {username:?} is listed twice"));
        }
    }
    let event_teams = check_teams("teams", &document.teams, &participants, &mut problems);

    for (i, challenge) in document.challenges.iter().enumerate() {
        let at = format!("challenges[{i}]");
        if challenge.name.trim().is_empty() {
            problems.push(format!("{at}.name: must not be empty"));
        }

        let mut kinds: HashMap<&str, Kind> = HashMap::new();
        for (j, measurement) in challenge.measurements.iter().enumerate() {
            let at = format!("{at}.measurements[{j}]");
            if measurement.key.trim().is_empty() {
                problems.push(format!("{at}.key: must not be empty"));
            } else if kinds
                .insert(measurement.key.as_str(), measurement.kind)
                .is_some()
            {
                problems.push(format!(
                    "{at}.key: {:?} is taken by another measurement",
                    measurement.key
                ));
            }
            if measurement.name.trim().is_empty() {
                problems.push(format!("{at}.name: must not be empty"));
            }
        }

        for (j, part) in challenge.scoring.iter().enumerate() {
            let at = format!("{at}.scoring[{j}]");
            match kinds.get(part.measurement()) {
                None => problems.push(format!(
                    "{at}.measurement: no measurement has the key {:?}",
                    part.measurement()
                )),
                Some(&kind) => {
                    if let Err(problem) = part.to_rule(kind) {
                        problems.push(format!("{at}: {problem}"));
                    }
                }
            }
        }

        let challenge_teams = if challenge.play == Play::ChallengeTeams {
            check_teams(
                &format!("{at}.teams"),
                &challenge.teams,
                &participants,
                &mut problems,
            )
        } else {
            if !challenge.teams.is_empty() {
                problems.push(format!(
                    "{at}.teams: only challenges played in challenge teams have teams of their own"
                ));
            }
            BTreeSet::new()
        };

        let mut competitors: BTreeSet<(&Option<String>, &Option<String>)> = BTreeSet::new();
        for (j, entry) in challenge.results.iter().enumerate() {
            let at = format!("{at}.results[{j}]");
            match (challenge.play, &entry.member, &entry.team) {
                (Play::Individual, Some(member), None) => {
                    if !participants.contains(member.as_str()) {
                        problems.push(format!("{at}.member: {member:?} is no participant"));
                    }
                }
                (Play::EventTeams, None, Some(team)) if !event_teams.contains(team.as_str()) => {
                    problems.push(format!("{at}.team: no event team is named {team:?}"));
                }
                (Play::ChallengeTeams, None, Some(team))
                    if !challenge_teams.contains(team.as_str()) =>
                {
                    problems.push(format!(
                        "{at}.team: no team of this challenge is named {team:?}"
                    ));
                }
                (Play::EventTeams | Play::ChallengeTeams, None, Some(_)) => {}
                (Play::Individual, _, _) => {
                    problems.push(format!("{at}: name a participant in `member` and no team"));
                }
                (Play::EventTeams | Play::ChallengeTeams, _, _) => {
                    problems.push(format!("{at}: name a team in `team` and no member"));
                }
            }
            if !competitors.insert((&entry.member, &entry.team)) {
                problems.push(format!("{at}: the competitor has results above already"));
            }
            for (key, value) in &entry.values {
                match kinds.get(key.as_str()) {
                    None => {
                        problems.push(format!("{at}.values.{key}: no measurement has this key"))
                    }
                    Some(&kind) => {
                        if let Err(problem) = value.to_stored(kind) {
                            problems.push(format!("{at}.values.{key}: {problem}"));
                        }
                    }
                }
            }
        }
    }
    problems
}

/// Checks teams at `path` and answers their names: names are present and distinct, and every
/// member is a participant in one of these teams at most.
fn check_teams<'a>(
    path: &str,
    teams: &'a [Team],
    participants: &BTreeSet<&str>,
    problems: &mut Vec<String>,
) -> BTreeSet<&'a str> {
    let mut names = BTreeSet::new();
    let mut placed: HashMap<&str, &str> = HashMap::new();
    for (i, team) in teams.iter().enumerate() {
        let at = format!("{path}[{i}]");
        if team.name.trim().is_empty() {
            problems.push(format!("{at}.name: must not be empty"));
        } else if !names.insert(team.name.as_str()) {
            problems.push(format!(
                "{at}.name: {:?} is taken by another team",
                team.name
            ));
        }
        for (j, member) in team.members.iter().enumerate() {
            if !participants.contains(member.as_str()) {
                problems.push(format!("{at}.members[{j}]: {member:?} is no participant"));
            } else if let Some(other) = placed.insert(member.as_str(), team.name.as_str()) {
                problems.push(format!(
                    "{at}.members[{j}]: {member:?} plays in the team {other:?} already"
                ));
            }
        }
    }
    names
}

/// Lowercase ASCII letters and digits, with hyphens between them.
fn is_slug(slug: &str) -> bool {
    !slug.is_empty()
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && !slug.contains("--")
        && slug
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn parse_date(text: &str) -> Option<time::Date> {
    time::Date::parse(text, format_description!("[year]-[month]-[day]")).ok()
}

/// Seconds from `h:mm:ss` or `m:ss`, with up to three decimals of a second. Minutes and seconds
/// after the leading unit have two digits and stay below 60.
fn parse_time(text: &str) -> Option<f64> {
    fn digits(text: &str) -> Option<u64> {
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        text.parse().ok()
    }
    let fields: Vec<&str> = text.split(':').collect();
    let (hours, minutes, seconds) = match fields[..] {
        [minutes, seconds] => (0, digits(minutes)?, seconds),
        [hours, minutes, seconds] if minutes.len() == 2 => {
            (digits(hours)?, digits(minutes)?, seconds)
        }
        _ => return None,
    };
    if fields.len() == 3 && minutes >= 60 {
        return None;
    }
    let (whole, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
    if whole.len() != 2 || fraction.len() > 3 || (seconds.contains('.') && fraction.is_empty()) {
        return None;
    }
    let whole = digits(whole)?;
    if whole >= 60 {
        return None;
    }
    let millis = if fraction.is_empty() {
        0
    } else {
        digits(&format!("{fraction:0<3}"))?
    };
    let total = hours
        .checked_mul(3600)?
        .checked_add(minutes.checked_mul(60)?)?
        + whole;
    Some(total as f64 + millis as f64 / 1000.0)
}

/// `h:mm:ss`, with the decimals of a second down to milliseconds where there are any.
fn format_time(seconds: f64) -> String {
    let millis = (seconds * 1000.0).round() as u64;
    let whole = millis / 1000;
    let mut text = format!("{}:{:02}:{:02}", whole / 3600, whole / 60 % 60, whole % 60);
    if !millis.is_multiple_of(1000) {
        let fraction = format!("{:03}", millis % 1000);
        text.push('.');
        text.push_str(fraction.trim_end_matches('0'));
    }
    text
}

fn finite(value: f64, name: &str) -> Result<f64, String> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(format!("{name}: must be a finite number"))
    }
}

fn one() -> f64 {
    1.0
}

/// Writes whole numbers without a fraction, as people write them.
fn number<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        serializer.serialize_i64(*value as i64)
    } else {
        serializer.serialize_f64(*value)
    }
}

#[cfg(test)]
mod tests {
    use super::{format_time, is_slug, parse_time};

    #[test]
    fn times_parse_in_both_forms() {
        assert_eq!(parse_time("1:02:03"), Some(3723.0));
        assert_eq!(parse_time("0:00:07.5"), Some(7.5));
        assert_eq!(parse_time("42:10"), Some(2530.0));
        assert_eq!(parse_time("90:00"), Some(5400.0));
        assert_eq!(parse_time("2:03.125"), Some(123.125));
    }

    #[test]
    fn malformed_times_are_refused() {
        for text in [
            "",
            "1",
            "1:2",
            "1:60",
            "1:61:00",
            "1:2:03",
            "a:00",
            "1:00.",
            "1:00.1234",
            "-1:00",
            "1:00:00:00",
            " 1:00",
        ] {
            assert_eq!(parse_time(text), None, "{text:?}");
        }
    }

    #[test]
    fn times_format_as_hours_minutes_seconds() {
        assert_eq!(format_time(3723.0), "1:02:03");
        assert_eq!(format_time(7.5), "0:00:07.5");
        assert_eq!(format_time(123.125), "0:02:03.125");
        for text in ["1:02:03", "0:00:07.5", "10:59:59.999"] {
            assert_eq!(format_time(parse_time(text).unwrap()), text);
        }
    }

    #[test]
    fn slugs_are_lowercase_words_with_inner_hyphens() {
        assert!(is_slug("summer-games-2030"));
        assert!(is_slug("day1"));
        for slug in [
            "",
            "-day",
            "day-",
            "two--hyphens",
            "Upper",
            "under_score",
            "space d",
        ] {
            assert!(!is_slug(slug), "{slug:?}");
        }
    }
}
