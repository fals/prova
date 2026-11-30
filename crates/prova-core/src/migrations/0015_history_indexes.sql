-- Every run ends by looking for known flaky tests it left out, starting from
-- every test that ever failed. Without an index that read every attempt ever
-- recorded (9 ms at 213k attempts, growing with history); failures are few.
CREATE INDEX attempts_failing ON attempts (test_id, run_id)
    WHERE outcome IN ('failed', 'errored');
-- Whether a passing result is faster than its test ever passed before with
-- the same code read the test's whole history; the runs of one code in one
-- suite are few.
CREATE INDEX runs_by_code ON runs (code, suite);
-- A test's history reads the notes of its counted runs (quiet output);
-- without an index that read every event of each of those runs.
CREATE INDEX events_notes ON events (run_id) WHERE kind = 'run_note';
