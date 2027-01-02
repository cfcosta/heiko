-- Private to the agents host. A transaction records the new state and
-- the recipient's intent before any cross-store delivery is attempted.
CREATE TABLE IF NOT EXISTS handoff (
    sender TEXT NOT NULL,
    key TEXT NOT NULL,
    body TEXT NOT NULL,
    due INTEGER,
    PRIMARY KEY (sender, key)
) STRICT;

CREATE INDEX IF NOT EXISTS handoff_due ON handoff(sender, due)
    WHERE due IS NOT NULL;

-- One attempt per host run. The immutable brief and return destination
-- survive both a later issue edit and a manual follow-up on the run.
CREATE TABLE IF NOT EXISTS checkout (
    run TEXT PRIMARY KEY,
    agent TEXT NOT NULL,
    assignment TEXT NOT NULL,
    attempt TEXT NOT NULL,
    watching INTEGER NOT NULL CHECK (watching IN (0, 1))
) STRICT;

CREATE INDEX IF NOT EXISTS checkout_active ON checkout(agent) WHERE watching=1;

CREATE TABLE IF NOT EXISTS mailbox (
    recipient TEXT PRIMARY KEY,
    issued INTEGER NOT NULL CHECK (issued > 0)
) STRICT;

CREATE TABLE IF NOT EXISTS pending (
    recipient TEXT NOT NULL REFERENCES mailbox(recipient),
    number INTEGER NOT NULL CHECK (number > 0),
    at INTEGER NOT NULL,
    notice TEXT NOT NULL,
    PRIMARY KEY (recipient, number)
) STRICT;

-- The chat of an app (ADR 0096). The log keeps every message. `number`
-- counts from 1 in each app.
CREATE TABLE IF NOT EXISTS chat_message (
    app TEXT NOT NULL,
    number INTEGER NOT NULL CHECK (number > 0),
    at INTEGER NOT NULL,
    said TEXT NOT NULL,
    PRIMARY KEY (app, number)
) STRICT;

CREATE TABLE IF NOT EXISTS chat_seen (
    app TEXT PRIMARY KEY,
    number INTEGER NOT NULL
) STRICT;

-- An agent's session for one app. `heard` is the last message its session
-- holds, `turns` the model turns whose answer is in the log.
CREATE TABLE IF NOT EXISTS chat_seat (
    app TEXT NOT NULL,
    agent TEXT NOT NULL,
    run TEXT,
    heard INTEGER NOT NULL DEFAULT 0,
    turns INTEGER NOT NULL DEFAULT 0,
    event TEXT,
    ended INTEGER,
    PRIMARY KEY (app, agent)
) STRICT;

-- Who has to answer, oldest first. Only the first one of an app has an
-- offer. `hop` counts the agents since the person wrote.
CREATE TABLE IF NOT EXISTS chat_turn (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    app TEXT NOT NULL,
    agent TEXT NOT NULL,
    hop INTEGER,
    offer TEXT
) STRICT;

CREATE INDEX IF NOT EXISTS chat_turn_app ON chat_turn(app, id);

-- One waiting turn reads everything said before it starts.
CREATE UNIQUE INDEX IF NOT EXISTS chat_turn_waiting ON chat_turn(app, agent)
    WHERE offer IS NULL;
