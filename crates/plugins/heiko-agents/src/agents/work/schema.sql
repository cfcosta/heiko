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
