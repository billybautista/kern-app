-- F-16d: the user's approval of what a session integrated. It covers exactly the
-- commits in `heads_json`: any later change asks again.

CREATE TABLE thread_stage_deliveries (
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    heads_json TEXT NOT NULL,
    prs_json TEXT NOT NULL,
    approved_at TEXT NOT NULL,
    PRIMARY KEY (thread_id, heads_json)
);
