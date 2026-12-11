-- Several suites as one intent (ADR 0040 section 3): `prova run a b c`
-- records a batch, so `prova wait <batch>` can continue it in its own mode.
-- Batch ids start with `b-`, which no run id (hex) does.
CREATE TABLE batches (
    id         TEXT PRIMARY KEY,
    mode       TEXT NOT NULL CHECK (mode IN ('first-failure', 'stall', 'done')),
    options    TEXT NOT NULL,           -- JSON: stall_after_ms, kill_after_ms, inject, keep_output
    root       TEXT NOT NULL,           -- the worktree whose prova.toml and files the suites use
    created_ms INTEGER NOT NULL
) STRICT;

-- run_id is claimed with the run itself, in one transaction, by whichever
-- waiter gets there first; it has no foreign key so a pruned run never
-- blocks a prune.
CREATE TABLE batch_suites (
    batch_id TEXT NOT NULL REFERENCES batches (id),
    position INTEGER NOT NULL CHECK (position >= 0),
    suite    TEXT NOT NULL,
    run_id   TEXT,                       -- NULL until the suite is started
    PRIMARY KEY (batch_id, position)
) STRICT;
