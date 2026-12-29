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
