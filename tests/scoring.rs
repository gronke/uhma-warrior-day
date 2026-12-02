//! The scoring rules of issue #1, on invented results.

use std::collections::BTreeMap;

use uhma::scoring::{Better, Rule, Standing, challenge_points, scoreboard, team_members_points};

fn values(pairs: &[(&'static str, f64)]) -> BTreeMap<&'static str, f64> {
    pairs.iter().copied().collect()
}

#[test]
fn points_multiply_the_value_by_the_factor() {
    let hits = values(&[("alice", 7.0), ("bob", 3.0)]);
    assert_eq!(Rule::Points { factor: 1.0 }.score(&hits), hits);
    assert_eq!(
        Rule::Points { factor: 2.0 }.score(&hits),
        values(&[("alice", 14.0), ("bob", 6.0)])
    );

    // A yes is stored as 1 and a no as 0.
    let finished = values(&[("alice", 1.0), ("bob", 0.0)]);
    assert_eq!(
        Rule::Points { factor: 3.0 }.score(&finished),
        values(&[("alice", 3.0), ("bob", 0.0)])
    );
}

#[test]
fn placement_counts_down_from_the_maximum() {
    let seconds = values(&[
        ("alice", 100.0),
        ("bob", 90.0),
        ("carol", 110.0),
        ("dave", 95.0),
    ]);
    let rule = Rule::Placement {
        better: Better::Lower,
        max: 10.0,
        limit: None,
    };
    assert_eq!(
        rule.score(&seconds),
        values(&[("alice", 8.0), ("bob", 10.0), ("carol", 7.0), ("dave", 9.0)])
    );

    let heights = values(&[("alice", 120.0), ("bob", 95.0)]);
    let rule = Rule::Placement {
        better: Better::Higher,
        max: 2.0,
        limit: None,
    };
    assert_eq!(
        rule.score(&heights),
        values(&[("alice", 2.0), ("bob", 1.0)])
    );
}

#[test]
fn equal_values_share_a_place_and_the_next_value_takes_the_next_place() {
    let seconds = values(&[
        ("alice", 90.0),
        ("bob", 95.0),
        ("carol", 95.0),
        ("dave", 100.0),
    ]);
    let rule = Rule::Placement {
        better: Better::Lower,
        max: 10.0,
        limit: None,
    };
    assert_eq!(
        rule.score(&seconds),
        values(&[("alice", 10.0), ("bob", 9.0), ("carol", 9.0), ("dave", 8.0)])
    );
}

#[test]
fn placement_never_goes_below_zero_so_a_maximum_of_one_rewards_the_winner_alone() {
    let hits = values(&[("alice", 3.0), ("bob", 5.0), ("carol", 4.0)]);
    let rule = Rule::Placement {
        better: Better::Higher,
        max: 1.0,
        limit: None,
    };
    assert_eq!(
        rule.score(&hits),
        values(&[("alice", 0.0), ("bob", 1.0), ("carol", 0.0)])
    );
}

#[test]
fn a_limit_restricts_the_placement_to_values_within_it() {
    let seconds = values(&[("alice", 80.0), ("bob", 120.0), ("carol", 90.0)]);
    let rule = Rule::Placement {
        better: Better::Lower,
        max: 3.0,
        limit: Some(100.0),
    };
    assert_eq!(
        rule.score(&seconds),
        values(&[("alice", 3.0), ("bob", 0.0), ("carol", 2.0)])
    );
}

#[test]
fn a_limit_rule_awards_its_points_within_the_limit_inclusive() {
    let seconds = values(&[("alice", 5000.0), ("bob", 5400.0), ("carol", 6000.0)]);
    let rule = Rule::Limit {
        better: Better::Lower,
        limit: 5400.0,
        points: 1.0,
    };
    assert_eq!(
        rule.score(&seconds),
        values(&[("alice", 1.0), ("bob", 1.0), ("carol", 0.0)])
    );

    let items = values(&[("alice", 2.0), ("bob", 3.0)]);
    let rule = Rule::Limit {
        better: Better::Higher,
        limit: 3.0,
        points: 2.0,
    };
    assert_eq!(rule.score(&items), values(&[("alice", 0.0), ("bob", 2.0)]));
}

#[test]
fn a_challenge_sums_its_parts() {
    // A point for finishing within the cut-off, one more for the fastest within it, and a point
    // per item found.
    let seconds = values(&[("alice", 4800.0), ("bob", 5100.0), ("carol", 5600.0)]);
    let items = values(&[("alice", 1.0), ("carol", 4.0), ("dave", 2.0)]);
    let points = challenge_points([
        (
            Rule::Limit {
                better: Better::Lower,
                limit: 5400.0,
                points: 1.0,
            },
            &seconds,
        ),
        (
            Rule::Placement {
                better: Better::Lower,
                max: 1.0,
                limit: Some(5400.0),
            },
            &seconds,
        ),
        (Rule::Points { factor: 1.0 }, &items),
    ]);
    assert_eq!(
        points,
        values(&[("alice", 3.0), ("bob", 1.0), ("carol", 4.0), ("dave", 2.0)])
    );
}

#[test]
fn team_members_receive_their_teams_points() {
    let points = values(&[("red", 3.0), ("blue", 1.0)]);
    let members = BTreeMap::from([("red", vec!["alice", "bob"]), ("blue", vec!["carol"])]);
    assert_eq!(
        team_members_points(&points, &members),
        values(&[("alice", 3.0), ("bob", 3.0), ("carol", 1.0)])
    );
}

#[test]
fn the_scoreboard_ranks_totals_and_equal_totals_share_a_place() {
    let participants = ["alice", "bob", "carol", "dave"];
    let challenges = [
        values(&[("alice", 3.0), ("bob", 1.0)]),
        values(&[("alice", 2.0), ("bob", 2.0), ("carol", 3.0)]),
    ];
    let standings = scoreboard(&participants, &challenges);
    let expected = [
        (1, "alice", vec![3.0, 2.0], 5.0),
        (2, "bob", vec![1.0, 2.0], 3.0),
        (2, "carol", vec![0.0, 3.0], 3.0),
        (4, "dave", vec![0.0, 0.0], 0.0),
    ]
    .map(|(place, participant, points, total)| Standing {
        place,
        participant,
        points,
        total,
    });
    assert_eq!(standings, expected);
}

#[test]
fn fractional_totals_that_are_equal_share_a_place() {
    let participants = ["alice", "bob"];
    let challenges = [
        values(&[("alice", 0.1), ("bob", 0.3)]),
        values(&[("alice", 0.2)]),
    ];
    let places: Vec<usize> = scoreboard(&participants, &challenges)
        .iter()
        .map(|standing| standing.place)
        .collect();
    assert_eq!(places, [1, 1]);
}
