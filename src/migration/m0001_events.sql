-- Members, events with their participants, challenges with what they measure and how that scores,
-- teams, and results. Times are stored in seconds, yes and no as 1 and 0.

-- The login work creates members and extends this table; until then only tests create them.
CREATE TABLE members (
    id INTEGER PRIMARY KEY,
    username TEXT NOT NULL UNIQUE CHECK (username <> ''),
    display_name TEXT NOT NULL CHECK (display_name <> ''),
    role TEXT NOT NULL DEFAULT 'member' CHECK (role IN ('member', 'organizer')),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'approved', 'disabled'))
) STRICT;

-- Dates are ISO 8601 (YYYY-MM-DD), so they compare as text.
CREATE TABLE events (
    id INTEGER PRIMARY KEY,
    slug TEXT NOT NULL UNIQUE CHECK (slug <> ''),
    name TEXT NOT NULL CHECK (name <> ''),
    description TEXT NOT NULL DEFAULT '',
    location TEXT NOT NULL DEFAULT '',
    starts_on TEXT,
    ends_on TEXT,
    CHECK (ends_on IS NULL OR (starts_on IS NOT NULL AND ends_on >= starts_on))
) STRICT;

CREATE TABLE participants (
    event_id INTEGER NOT NULL REFERENCES events (id) ON DELETE CASCADE,
    member_id INTEGER NOT NULL REFERENCES members (id),
    status TEXT NOT NULL CHECK (status IN ('requested', 'confirmed', 'declined')),
    PRIMARY KEY (event_id, member_id)
) STRICT;

-- Description and rules are Markdown.
CREATE TABLE challenges (
    id INTEGER PRIMARY KEY,
    event_id INTEGER NOT NULL REFERENCES events (id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    name TEXT NOT NULL CHECK (name <> ''),
    description TEXT NOT NULL DEFAULT '',
    rules TEXT NOT NULL DEFAULT '',
    play TEXT NOT NULL CHECK (play IN ('individual', 'event_teams', 'challenge_teams')),
    UNIQUE (event_id, position)
) STRICT;

CREATE TABLE measurements (
    id INTEGER PRIMARY KEY,
    challenge_id INTEGER NOT NULL REFERENCES challenges (id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    key TEXT NOT NULL CHECK (key <> ''),
    name TEXT NOT NULL CHECK (name <> ''),
    kind TEXT NOT NULL CHECK (kind IN ('number', 'time', 'yes_no')),
    unit TEXT NOT NULL DEFAULT '',
    UNIQUE (challenge_id, key),
    UNIQUE (challenge_id, position),
    -- The target of the scoring parts' key, which keeps a part on a measurement of its challenge.
    UNIQUE (challenge_id, id)
) STRICT;

-- `points` is the factor of a points part, the maximum of a placement and what a limit awards.
-- `limit_value` is required by a limit and optional for a placement.
CREATE TABLE scoring_parts (
    id INTEGER PRIMARY KEY,
    challenge_id INTEGER NOT NULL,
    measurement_id INTEGER NOT NULL,
    position INTEGER NOT NULL,
    rule TEXT NOT NULL CHECK (rule IN ('points', 'placement', 'limit')),
    better TEXT NOT NULL CHECK (better IN ('higher', 'lower')),
    points REAL NOT NULL,
    limit_value REAL,
    FOREIGN KEY (challenge_id, measurement_id) REFERENCES measurements (challenge_id, id) ON DELETE CASCADE,
    UNIQUE (challenge_id, position),
    CHECK (rule <> 'limit' OR limit_value IS NOT NULL),
    CHECK (rule <> 'points' OR limit_value IS NULL)
) STRICT;

-- Event teams play across challenges and have no challenge; challenge teams belong to one.
CREATE TABLE teams (
    id INTEGER PRIMARY KEY,
    event_id INTEGER NOT NULL REFERENCES events (id) ON DELETE CASCADE,
    challenge_id INTEGER REFERENCES challenges (id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (name <> '')
) STRICT;
CREATE UNIQUE INDEX teams_of_events ON teams (event_id, name) WHERE challenge_id IS NULL;
CREATE UNIQUE INDEX teams_of_challenges ON teams (challenge_id, name) WHERE challenge_id IS NOT NULL;

CREATE TABLE team_members (
    team_id INTEGER NOT NULL REFERENCES teams (id) ON DELETE CASCADE,
    member_id INTEGER NOT NULL REFERENCES members (id),
    PRIMARY KEY (team_id, member_id)
) STRICT;

-- A result belongs to a member or to a team, never to both.
CREATE TABLE results (
    id INTEGER PRIMARY KEY,
    measurement_id INTEGER NOT NULL REFERENCES measurements (id) ON DELETE CASCADE,
    member_id INTEGER REFERENCES members (id),
    team_id INTEGER REFERENCES teams (id) ON DELETE CASCADE,
    value REAL NOT NULL,
    CHECK ((member_id IS NULL) <> (team_id IS NULL))
) STRICT;
CREATE UNIQUE INDEX results_of_members ON results (measurement_id, member_id) WHERE member_id IS NOT NULL;
CREATE UNIQUE INDEX results_of_teams ON results (measurement_id, team_id) WHERE team_id IS NOT NULL;
