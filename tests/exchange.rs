//! Export and import of event documents (issue #17), on a database in memory and invented data.

use std::collections::BTreeMap;

use sea_orm::{ActiveModelTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryOrder, Set};
use uhma::entity::{event, measurement, member, participant, result};
use uhma::exchange::{self, Document, Error, Kind, Play};
use uhma::scoring::{challenge_points, scoreboard, team_members_points};

/// An event with every kind of challenge: individual, in event teams, in challenge teams, and
/// one that only has its description yet. It is written as an export writes it.
const DOCUMENT: &str = r#"{
  "format": "uhma-event",
  "version": 1,
  "event": {
    "slug": "test-day",
    "name": "Test Day",
    "description": "A day of *games*.",
    "location": "Meadow",
    "starts_on": "2030-06-15",
    "ends_on": "2030-06-16"
  },
  "participants": ["alice", "bob", "carol", "dave"],
  "teams": [
    {"name": "Red", "members": ["alice", "bob"]},
    {"name": "Blue", "members": ["carol", "dave"]}
  ],
  "challenges": [
    {
      "name": "Sprint",
      "rules": "Run to the oak and back.",
      "play": "individual",
      "measurements": [{"key": "time", "name": "Time", "kind": "time"}],
      "scoring": [
        {"rule": "limit", "measurement": "time", "better": "lower", "limit": "0:01:30", "points": 1},
        {"rule": "placement", "measurement": "time", "better": "lower", "max": 1, "limit": "0:01:30"}
      ],
      "results": [
        {"member": "alice", "values": {"time": "0:01:12.5"}},
        {"member": "bob", "values": {"time": "0:01:45"}}
      ]
    },
    {
      "name": "Tug of war",
      "play": "event_teams",
      "measurements": [{"key": "won", "name": "Won", "kind": "yes_no"}],
      "scoring": [{"rule": "points", "measurement": "won", "factor": 1}],
      "results": [
        {"team": "Red", "values": {"won": true}},
        {"team": "Blue", "values": {"won": false}}
      ]
    },
    {
      "name": "Relay",
      "play": "challenge_teams",
      "teams": [
        {"name": "Green", "members": ["alice", "carol"]},
        {"name": "Yellow", "members": ["bob", "dave"]}
      ],
      "measurements": [
        {"key": "batons", "name": "Batons passed", "kind": "number"},
        {"key": "height", "name": "Tower height", "kind": "number", "unit": "cm"}
      ],
      "scoring": [
        {"rule": "points", "measurement": "batons", "factor": 0.5},
        {"rule": "placement", "measurement": "height", "better": "higher", "max": 1}
      ],
      "results": [
        {"team": "Green", "values": {"batons": 4, "height": 120.5}},
        {"team": "Yellow", "values": {"batons": 6, "height": 95}}
      ]
    },
    {
      "name": "Quiz",
      "description": "The questions follow.",
      "play": "individual"
    }
  ]
}"#;

async fn database() -> DatabaseConnection {
    let db = uhma::db::open_in_memory().await.unwrap();
    for name in ["alice", "bob", "carol", "dave"] {
        member::ActiveModel {
            username: Set(name.to_owned()),
            display_name: Set(name.to_uppercase()),
            ..Default::default()
        }
        .insert(&db)
        .await
        .unwrap();
    }
    db
}

fn document() -> Document {
    exchange::from_json(DOCUMENT).unwrap()
}

/// The problems of an import that must fail validation.
async fn problems(db: &DatabaseConnection, document: &Document) -> Vec<String> {
    match exchange::import(db, document).await {
        Err(Error::Invalid(problems)) => problems,
        other => panic!("expected problems, got {other:?}"),
    }
}

async fn count(db: &DatabaseConnection, table: &str) -> u64 {
    match table {
        "events" => event::Entity::find().count(db).await.unwrap(),
        "results" => result::Entity::find().count(db).await.unwrap(),
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn an_export_returns_what_the_import_took() {
    let db = database().await;
    exchange::import(&db, &document()).await.unwrap();
    assert_eq!(exchange::export(&db, "test-day").await.unwrap(), document());
}

#[tokio::test]
async fn exported_json_reads_back_and_writes_numbers_and_times_as_people_do() {
    let db = database().await;
    exchange::import(&db, &document()).await.unwrap();
    let json = exchange::to_json(&exchange::export(&db, "test-day").await.unwrap());
    assert_eq!(exchange::from_json(&json).unwrap(), document());
    assert!(json.contains(r#""max": 1,"#), "{json}");
    assert!(json.contains(r#""factor": 0.5"#), "{json}");
    assert!(json.contains(r#""height": 95"#), "{json}");
    assert!(json.contains(r#""time": "0:01:12.5""#), "{json}");
    assert!(json.contains(r#""limit": "0:01:30""#), "{json}");
    assert!(json.ends_with("}\n"));
}

#[tokio::test]
async fn named_members_become_confirmed_participants() {
    let db = database().await;
    exchange::import(&db, &document()).await.unwrap();
    let usernames: BTreeMap<i64, String> = member::Entity::find()
        .all(&db)
        .await
        .unwrap()
        .into_iter()
        .map(|member| (member.id, member.username))
        .collect();
    let mut statuses: Vec<(String, participant::Status)> = participant::Entity::find()
        .all(&db)
        .await
        .unwrap()
        .into_iter()
        .map(|participant| {
            (
                usernames[&participant.member_id].clone(),
                participant.status,
            )
        })
        .collect();
    statuses.sort_by(|a, b| a.0.cmp(&b.0));
    let confirmed = ["alice", "bob", "carol", "dave"]
        .map(|name| (name.to_owned(), participant::Status::Confirmed));
    assert_eq!(statuses, confirmed);
}

#[tokio::test]
async fn times_are_stored_in_seconds_and_yes_as_one() {
    let db = database().await;
    exchange::import(&db, &document()).await.unwrap();
    let keys: BTreeMap<i64, String> = measurement::Entity::find()
        .all(&db)
        .await
        .unwrap()
        .into_iter()
        .map(|measurement| (measurement.id, measurement.key))
        .collect();
    let stored: Vec<(String, f64)> = result::Entity::find()
        .order_by_asc(result::Column::Id)
        .all(&db)
        .await
        .unwrap()
        .into_iter()
        .map(|stored| (keys[&stored.measurement_id].clone(), stored.value))
        .filter(|(key, _)| key == "time" || key == "won")
        .collect();
    assert_eq!(
        stored,
        [("time", 72.5), ("time", 105.0), ("won", 1.0), ("won", 0.0)]
            .map(|(k, v)| (k.to_owned(), v))
    );
}

#[tokio::test]
async fn the_scores_of_a_document_follow_the_rules() {
    let document = document();
    let participants = document.participants.clone();
    let event_teams: BTreeMap<String, Vec<String>> = document
        .teams
        .iter()
        .map(|team| (team.name.clone(), team.members.clone()))
        .collect();
    let mut challenges = Vec::new();
    for challenge in &document.challenges {
        let kinds: BTreeMap<&str, Kind> = challenge
            .measurements
            .iter()
            .map(|measurement| (measurement.key.as_str(), measurement.kind))
            .collect();
        let mut values: BTreeMap<&str, BTreeMap<String, f64>> = BTreeMap::new();
        for entry in &challenge.results {
            let competitor = entry.member.clone().or(entry.team.clone()).unwrap();
            for (key, value) in &entry.values {
                let stored = value.to_stored(kinds[key.as_str()]).unwrap();
                values
                    .entry(key)
                    .or_default()
                    .insert(competitor.clone(), stored);
            }
        }
        let empty = BTreeMap::new();
        let points = challenge_points(challenge.scoring.iter().map(|part| {
            let rule = part.to_rule(kinds[part.measurement()]).unwrap();
            (rule, values.get(part.measurement()).unwrap_or(&empty))
        }));
        let teams: BTreeMap<String, Vec<String>> = match challenge.play {
            Play::Individual => {
                challenges.push(points);
                continue;
            }
            Play::EventTeams => event_teams.clone(),
            Play::ChallengeTeams => challenge
                .teams
                .iter()
                .map(|team| (team.name.clone(), team.members.clone()))
                .collect(),
        };
        challenges.push(team_members_points(&points, &teams));
    }

    let standings: Vec<(usize, String, f64)> = scoreboard(&participants, &challenges)
        .into_iter()
        .map(|standing| (standing.place, standing.participant, standing.total))
        .collect();
    // Sprint: alice finishes within the cut-off and fastest (2), bob outside it (0).
    // Tug of war: team Red, alice and bob, wins (1 each).
    // Relay: Green, alice and carol, passes 4 batons (2) and builds the higher tower (1);
    // Yellow, bob and dave, passes 6 batons (3).
    assert_eq!(
        standings,
        [
            (1, "alice", 6.0),
            (2, "bob", 4.0),
            (3, "carol", 3.0),
            (3, "dave", 3.0)
        ]
        .map(|(place, name, total)| (place, name.to_owned(), total))
    );
}

#[tokio::test]
async fn an_import_reports_every_problem_at_once_and_writes_nothing() {
    let db = database().await;
    let mut document = document();
    document.participants.push("mallory".into());
    document.participants.push("alice".into());
    document.event.ends_on = Some("2030-06-14".into());
    document.teams[1].members.push("erin".into());
    let sprint = &mut document.challenges[0];
    sprint.results[1].member = Some("erin".into());
    sprint.results[0]
        .values
        .insert("time".into(), exchange::Value::Number(72.5));
    sprint.results.push(sprint.results[0].clone());
    let tug = &mut document.challenges[1];
    tug.results[0].team = Some("Purple".into());
    tug.results[1].member = Some("carol".into());
    let relay = &mut document.challenges[2];
    relay.teams[1].members.push("alice".into());
    relay.results[0]
        .values
        .insert("weight".into(), exchange::Value::Number(1.0));

    assert_eq!(
        problems(&db, &document).await,
        [
            "event.ends_on: lies before starts_on",
            "participants[4]: unknown member \"mallory\"",
            "participants[5]: \"alice\" is listed twice",
            "teams[1].members[2]: \"erin\" is no participant",
            "challenges[0].results[0].values.time: expected a time like \"1:02:03\"",
            "challenges[0].results[1].member: \"erin\" is no participant",
            "challenges[0].results[2]: the competitor has results above already",
            "challenges[0].results[2].values.time: expected a time like \"1:02:03\"",
            "challenges[1].results[0].team: no event team is named \"Purple\"",
            "challenges[1].results[1]: name a team in `team` and no member",
            "challenges[2].teams[1].members[2]: \"alice\" plays in the team \"Green\" already",
            "challenges[2].results[0].values.weight: no measurement has this key",
        ]
    );
    assert_eq!(count(&db, "events").await, 0);
    assert_eq!(count(&db, "results").await, 0);
}

#[tokio::test]
async fn scoring_parts_must_fit_their_measurements() {
    let db = database().await;
    let mut json: serde_json::Value = serde_json::from_str(DOCUMENT).unwrap();
    json["challenges"][0]["scoring"] = serde_json::json!([
        {"rule": "points", "measurement": "time"},
        {"rule": "placement", "measurement": "time", "max": -1},
        {"rule": "limit", "measurement": "time", "limit": 90, "points": 1},
        {"rule": "points", "measurement": "distance"}
    ]);
    let document: Document = serde_json::from_value(json).unwrap();
    assert_eq!(
        problems(&db, &document).await,
        [
            "challenges[0].scoring[0]: a points part needs a number or a yes/no measurement",
            "challenges[0].scoring[1]: max: must not be negative",
            "challenges[0].scoring[2]: limit: expected a time like \"1:02:03\"",
            "challenges[0].scoring[3].measurement: no measurement has the key \"distance\"",
        ]
    );
}

#[tokio::test]
async fn an_event_needs_a_free_slug_valid_dates_and_a_name() {
    let db = database().await;
    exchange::import(&db, &document()).await.unwrap();
    assert_eq!(
        problems(&db, &document()).await,
        ["event.slug: an event with the slug \"test-day\" exists"]
    );

    let mut document = document();
    document.event.slug = "Test Day".into();
    document.event.name = " ".into();
    document.event.starts_on = Some("2030-02-30".into());
    assert_eq!(
        problems(&db, &document).await,
        [
            "event.slug: \"Test Day\" is not lowercase letters, digits and inner hyphens",
            "event.name: must not be empty",
            "event.starts_on: expected a date like \"2030-06-15\"",
        ]
    );

    document.event.starts_on = None;
    let found = problems(&db, &document).await;
    assert!(
        found.contains(&"event.ends_on: needs starts_on".to_owned()),
        "{found:?}"
    );
}

#[tokio::test]
async fn other_formats_and_versions_are_refused_before_anything_else() {
    let db = database().await;
    let mut document = document();
    document.format = "other-event".into();
    document.version = 2;
    document.participants.push("mallory".into());
    assert_eq!(
        problems(&db, &document).await,
        [
            "format: expected \"uhma-event\", found \"other-event\"",
            "version: expected 1, found 2",
        ]
    );
}

#[test]
fn unknown_and_missing_fields_are_syntax_errors() {
    let unknown = DOCUMENT.replace(r#""location""#, r#""place""#);
    assert!(matches!(
        exchange::from_json(&unknown),
        Err(Error::Syntax(_))
    ));
    let missing = DOCUMENT.replace(r#""play": "individual","#, "");
    assert!(matches!(
        exchange::from_json(&missing),
        Err(Error::Syntax(_))
    ));
    let unknown_rule = DOCUMENT.replace(r#""rule": "limit""#, r#""rule": "bonus""#);
    assert!(matches!(
        exchange::from_json(&unknown_rule),
        Err(Error::Syntax(_))
    ));
}

#[tokio::test]
async fn an_unknown_slug_is_not_found() {
    let db = database().await;
    assert!(matches!(
        exchange::export(&db, "no-such-day").await,
        Err(Error::NotFound(slug)) if slug == "no-such-day"
    ));
}
