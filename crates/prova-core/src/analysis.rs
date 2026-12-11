//! History and flake statistics over stored attempts (ADR 0006).

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use crate::model::Outcome;
use crate::store::{Result, Store};

/// Final outcome of one test in one run, plus whether it needed retries.
#[derive(Debug, Clone, Serialize)]
pub struct TestRun {
    pub run: String,
    pub code: String,
    pub created_ms: u64,
    pub outcome: Outcome,
    pub attempts: u32,
    /// Failed at least once, then passed, in the same run.
    pub passed_on_retry: bool,
    /// Passed in one execution and failed in a later one of the same run
    /// (`go test -count=N`: a failure in any fails the test, 0029): flaky
    /// evidence from a run that failed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub passed_and_failed: bool,
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// The run's environment fingerprint (name -> hash of value).
    #[serde(skip)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TestStats {
    pub test_id: String,
    pub display: String,
    /// The test binary, when tests of other binaries share the name
    /// (ADR 0031 section 2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// The suite whose history this is (an ad hoc command is its own suite):
    /// a history is never shared across suites (ADR 0037).
    pub suite: String,
    /// The command an ad hoc suite (`cmd:...`) stands for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suite_command: Option<String>,
    /// Other names of the same test (a Go test recorded bare and
    /// package-qualified): a quarantine of either covers it.
    #[serde(skip)]
    pub aliases: Vec<String>,
    pub runs: usize,
    pub failures: usize,
    pub failure_rate: f64,
    /// Outcome changes between consecutive runs, oldest to newest.
    pub transitions: usize,
    pub passed_on_retry: usize,
    /// Code versions on which the test both passed and failed.
    pub flips_on_same_code: usize,
    pub flaky: bool,
    /// Failed its last 3 runs in a row: failing now, whatever its past.
    #[serde(default)]
    pub failing_now: bool,
    /// Runs of those counted whose output hid passing tests (quiet output):
    /// the failure rate counts failures only.
    #[serde(default)]
    pub passes_unseen: usize,
    /// Passed and failed on the same code only with different environment
    /// variables: these names differ.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub env_dependent: Vec<String>,
    /// Its size from what it used (ADR 0025), never from its duration.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<SizeView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub p50_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub p95_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_passed: Option<(String, String)>,
    /// Newest first.
    pub recent: Vec<TestRun>,
    /// Runs cut short (cancelled, killed, stalled out) while this test was
    /// running: it is no result, but it may be why (round 17: a hung test
    /// showed "0 runs"). Newest first, at most 10.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cut_short: Vec<CutShortRun>,
}

/// A run that ended before a test did.
#[derive(Debug, Clone, Serialize)]
pub struct CutShortRun {
    pub run: String,
    pub code: String,
    pub status: String,
}

/// The runs cut short in which the test (by name) was running.
fn cut_short_runs(store: &Store, test_id: &str) -> Result<Vec<CutShortRun>> {
    let mut stmt = store.conn().prepare(&same_sql(
        "SELECT DISTINCT r.id, r.code, r.status, r.created_ms
           FROM attempts a JOIN runs r ON r.id = a.run_id
          WHERE a.test_id IN (SELECT t2.id FROM tests t1 JOIN tests t2 ON {SAME}
                               WHERE t1.id = ?1)
            AND a.outcome = 'errored' AND r.status <> 'finished'
            AND a.message LIKE 'test did not finish before the run ended%'
            AND r.id NOT IN (SELECT run_id FROM forgotten)
          ORDER BY r.created_ms DESC LIMIT 10",
    ))?;
    let rows = stmt
        .query_map(params![test_id], |r| {
            Ok(CutShortRun {
                run: r.get(0)?,
                code: r.get(1)?,
                status: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// What makes two stored tests one test for history (ADR 0037), as the
/// `ON` of a self join of `tests` (`t1` the test asked about, `t2` another):
/// the same suite, and the same name and place. A test of no place (quiet
/// `cargo test` names no crate) is that of other results of no place, never
/// of a known one. A Go name recorded bare (text with no package) is the
/// qualified one only when the suite knows the name in one place: a name
/// shared by several places is never matched to one of them.
const SAME_TEST_ON: &str = "(t2.suite = t1.suite AND (
                (t2.display = t1.display
                   AND COALESCE(t2.file, '') = COALESCE(t1.file, ''))
                OR (t2.name = t1.name
                   AND ((t1.file IS NULL AND t1.path = '[]') OR (t2.file IS NULL AND t2.path = '[]'))
                   AND (SELECT COUNT(DISTINCT COALESCE(x.file, '') || '|' || x.path) FROM tests x
                        WHERE x.suite = t1.suite AND x.name = t1.name AND NOT (x.file IS NULL AND x.path = '[]')
                          AND COALESCE(x.file, '') NOT LIKE '(package pending)%'
                          AND COALESCE(x.file, '') <> '(unknown directory)') < 2)))";

fn same_sql(sql: &str) -> String {
    sql.replace("{SAME}", SAME_TEST_ON)
}

/// A name recorded bare (`TestX`, from text output that named no package)
/// and its qualified form (`pkg::TestX`, `example.com/pkg::TestX`) are one
/// test: the same name, or one is the other behind a `::` or `/`.
pub fn same_test_name(a: &str, b: &str) -> bool {
    let tail = |long: &str, short: &str| {
        long.strip_suffix(short)
            .is_some_and(|head| head.ends_with("::") || head.ends_with('/'))
    };
    a == b || tail(a, b) || tail(b, a)
}

/// Names tests with their place where several places hold one name
/// (ADR 0031 section 2): `tests::flaky` alone when only one test binary
/// has it, `tests::flaky (geo)` when two do. A result of unknown place (quiet
/// `cargo test` names no binary) keeps the bare name.
pub struct Names<'a> {
    store: &'a Store,
    shared: std::cell::RefCell<BTreeMap<String, bool>>,
}

impl<'a> Names<'a> {
    pub fn new(store: &'a Store) -> Names<'a> {
        Names {
            store,
            shared: Default::default(),
        }
    }

    /// The place to show for a test of this name and file: `None` when the
    /// name is not shared.
    pub fn place(&self, display: &str, file: Option<&str>) -> Option<String> {
        let file = file.filter(|f| !f.is_empty() && !f.starts_with("(package pending)"))?;
        // An ambiguous result is its run's own: never the same as another's.
        if file.starts_with(crate::model::AMBIGUOUS_PLACE) {
            return Some(file.to_owned());
        }
        let shared = *self
            .shared
            .borrow_mut()
            .entry(display.to_owned())
            .or_insert_with(|| {
                crate::quarantine::files_of(self.store, display).is_ok_and(|f| f.len() > 1)
            });
        shared.then(|| file.to_owned())
    }

    /// The name to show and to group by.
    pub fn name(&self, display: &str, file: Option<&str>) -> String {
        match self.place(display, file) {
            Some(p) => format!("{display} {}", crate::model::place_label(&p)),
            None => display.to_owned(),
        }
    }
}

/// A place in the form that compares: no `./`, no trailing slash, no test
/// file suffix, `.` for `/` (`tests/test_calc.py` and `tests.test_calc` are
/// one place, so are `./a` and `ex/a`'s last part).
fn place_form(s: &str) -> String {
    let mut s = s.trim().replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_owned();
    }
    let mut s = s.trim_end_matches('/').to_owned();
    for suffix in [
        ".test.js",
        ".test.ts",
        ".test.tsx",
        ".test.jsx",
        ".test.mjs",
        ".spec.js",
        ".spec.ts",
        ".spec.tsx",
        ".spec.jsx",
        ".py",
        ".js",
        ".ts",
        ".tsx",
        ".jsx",
        ".go",
        ".rs",
        ".java",
        ".cs",
    ] {
        if let Some(rest) = s.strip_suffix(suffix) {
            s = rest.to_owned();
            break;
        }
    }
    s.replace('/', ".")
}

/// Whether the place `wanted` (what `--in` says) names the place of a test:
/// its test binary (Rust), else its package, module or file (the first part
/// of its name). Whole parts: `a` is `ex/a` but not `ex/data`.
pub fn place_matches(wanted: &str, file: Option<&str>, path: &[String]) -> bool {
    place_rank(wanted, file, path) > 0
}

/// How well `wanted` names a test's place: 2 the same place, 1 the end of
/// it (`a` for `ex/a`), 0 not it. `tests/test_calc.py` is the same place as
/// `tests.test_calc`, and only the end of `sub2.tests.test_calc`.
pub fn place_rank(wanted: &str, file: Option<&str>, path: &[String]) -> u8 {
    let Some(place) = place_label(file, path) else {
        return 0;
    };
    let (w, p) = (place_form(wanted), place_form(&place));
    if w.is_empty() {
        0
    } else if w == p {
        2
    } else {
        // A crate names its integration tests (`calc` for `calc::it`).
        u8::from(
            p.ends_with(&format!(".{w}"))
                || w.ends_with(&format!(".{p}"))
                || p.starts_with(&format!("{w}::")),
        )
    }
}

/// The place `--in` names for a stored test: its binary (Rust), else the
/// package, module or file at the head of its name (Go, pytest, Vitest). A
/// Rust module path (`tests`) is no place: a test with no binary and a bare
/// first part has none.
pub fn place_label(file: Option<&str>, path: &[String]) -> Option<String> {
    file.filter(|f| !f.is_empty() && !f.starts_with("(package pending)"))
        .map(str::to_owned)
        .or_else(|| {
            path.first()
                // A Go module's root package has no `/` or `.` (`calc`):
                // its tests are told by their names (`place_of_test` puts
                // the test's own name after the path).
                .filter(|p| {
                    p.contains(['/', '.'])
                        || (path.len() == 2
                            && ["Test", "Benchmark", "Example", "Fuzz"]
                                .iter()
                                .any(|g| path[1].starts_with(g)))
                })
                .map(|p| p.to_owned())
        })
}

/// Keeps what `--in wanted` names: the tests of the exact place when there
/// are any, else those of a place it ends. `place` gives a test's file and
/// name path.
pub fn retain_in_place<T>(
    items: &mut Vec<T>,
    wanted: &str,
    place: impl Fn(&T) -> (Option<String>, Vec<String>),
) {
    let ranks: Vec<u8> = items
        .iter()
        .map(|t| {
            let (file, path) = place(t);
            place_rank(wanted, file.as_deref(), &path)
        })
        .collect();
    let best = ranks.iter().copied().max().unwrap_or(0);
    let mut i = 0;
    items.retain(|_| {
        i += 1;
        best > 0 && ranks[i - 1] == best
    });
}

/// The place of a stored test, as `--in` names it: its binary, else the
/// first part of its name; `None` for a test that has neither.
pub fn place_of_test(
    store: &Store,
    test_id: &str,
) -> Result<Option<(Option<String>, Vec<String>)>> {
    let row: Option<(Option<String>, String, String)> = store
        .conn()
        .query_row(
            "SELECT file, path, name FROM tests WHERE id = ?1",
            params![test_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    Ok(row.map(|(file, path, name)| {
        let mut path: Vec<String> = serde_json::from_str(&path).unwrap_or_default();
        // The test's own name closes the path: `place_label` tells a Go
        // root package from a Rust module by it.
        path.push(name);
        (file, path)
    }))
}

/// Nearest-rank percentile of a sorted slice.
pub fn percentile(sorted: &[u64], p: f64) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = ((p / 100.0) * sorted.len() as f64).ceil().max(1.0) as usize;
    Some(sorted[rank.min(sorted.len()) - 1])
}

/// A test's counted passes, newest result first by the index on
/// (test_id, ts_ms), for `newest_by_creation`: sorting all its history
/// took longer. A Go name seen before its package (`(package pending) #N`)
/// is superseded in every run, so it has none: its history, read to the
/// end to find that, is not read at all.
const USUAL_PASSES: &str = "SELECT a.ts_ms, r.created_ms, r.id, a.duration_ms
       FROM tests p CROSS JOIN attempts a ON a.test_id = p.id JOIN runs r ON r.id = a.run_id
      WHERE p.id = ?1 AND COALESCE(p.file, '') NOT LIKE '(package pending) #%'
        AND a.outcome = 'passed' AND a.duration_ms IS NOT NULL
        AND r.status = 'finished'
        AND r.id NOT IN (SELECT run_id FROM forgotten)
        AND NOT EXISTS (SELECT 1 FROM events w WHERE w.run_id = r.id AND w.kind = 'run_warning'
                        AND w.payload LIKE '%; no evidence about the tests%')
        AND NOT EXISTS (SELECT 1 FROM superseded s WHERE s.run_id = a.run_id AND s.test_id = a.test_id)
      ORDER BY a.ts_ms DESC";

/// The values of the `k` rows whose runs were created last (newest first),
/// and how many rows were read to find them. `rows` come newest result
/// first: columns 0 to 2 are the result's time, its run's creation time
/// and run id, column 3 the value. A result is never older than its run
/// (the store clamps it), so once the next result is older than the
/// `k`-th newest creation found, no row left can be among them. Runs overlap: ordering by
/// result time alone took a run that started first and finished last for
/// the latest one (RC probe of 0.3.4).
fn newest_by_creation<T: rusqlite::types::FromSql>(
    mut rows: rusqlite::Rows<'_>,
    k: usize,
) -> Result<(Vec<T>, usize)> {
    let mut best: Vec<((i64, String, i64), T)> = Vec::new();
    let mut read = 0;
    while let Some(row) = rows.next()? {
        let ts: i64 = row.get(0)?;
        if best.len() >= k && best.last().is_none_or(|((created, _, _), _)| ts < *created) {
            break;
        }
        read += 1;
        best.push(((row.get(1)?, row.get(2)?, ts), row.get(3)?));
        best.sort_by(|a, b| b.0.cmp(&a.0));
        best.truncate(k);
    }
    Ok((best.into_iter().map(|(_, v)| v).collect(), read))
}

/// The durations of a test's 20 latest passes, ranked by the creation of
/// their runs (a run that passed it more than once fills more than one),
/// and how many results were read to find them.
fn usual_passes(store: &Store, test_id: &str) -> Result<(Vec<u64>, usize)> {
    let mut stmt = store.conn().prepare(USUAL_PASSES)?;
    let (ms, read) = newest_by_creation::<i64>(stmt.query(params![test_id])?, 20)?;
    Ok((ms.into_iter().map(|d| d.max(0) as u64).collect(), read))
}

/// The p95 of a test's recent passing durations, for the slow budget of a
/// test that just started. `stats` answers the same and much more; that is
/// too much to read once per test while a run records (issue 91). Only
/// finished, remembered, verified runs count, as in `stats`. A test not yet
/// recorded in its suite has no history (ADR 0037).
pub fn usual_p95_ms(store: &Store, test_id: &str) -> Result<Option<u64>> {
    let (mut ms, _) = usual_passes(store, test_id)?;
    ms.sort_unstable();
    // Nothing but zeros: a framework that reports no time (round 17).
    if ms.iter().all(|d| *d == 0) {
        ms.clear();
    }
    Ok(percentile(&ms, 95.0))
}

/// A passing result of a run that cannot have come from running the test
/// now: it reports, or the test always took before (with the same code),
/// longer than the whole run (round 9: a Makefile that echoes
/// `test x ... ok`, a stale JUnit file refreshed by touch).
#[derive(Debug, PartialEq, Eq)]
pub enum Implausible {
    Own { display: String, ms: i64 },
    History { display: String, fastest_ms: i64 },
}

/// Earlier passes of a result's test with the same code (?3; changed code
/// may be faster), in its suite (?4: a test belongs to one suite, so other
/// suites' runs never hold it). Recording a run asks this of every passing
/// test, so it reads the fewer of two: the suite's runs of that code
/// (`BY_RUNS`, when there are few), or else the test's own results
/// (`BY_TEST`). Either alone can be long: a test with a long history, or a
/// code with many runs (outside git every run has the same code) and a test
/// new to it.
const SAME_CODE_PASSES_BY_RUNS: &str = "FROM runs r CROSS JOIN attempts h
          ON h.run_id = r.id AND h.test_id = a.test_id
         WHERE r.code = ?3 AND r.suite = ?4 AND r.id <> a.run_id AND r.status = 'finished'
           AND h.outcome = 'passed' AND h.duration_ms IS NOT NULL";
const SAME_CODE_PASSES_BY_TEST: &str = "FROM attempts h CROSS JOIN runs r ON r.id = h.run_id
         WHERE h.test_id = a.test_id AND r.code = ?3 AND r.suite = ?4 AND r.id <> a.run_id
           AND r.status = 'finished'
           AND h.outcome = 'passed' AND h.duration_ms IS NOT NULL";

/// Above this many runs of one code in a suite, earlier passes are read by
/// test.
const FEW_RUNS_OF_A_CODE: i64 = 200;

/// Each passing result of run ?1: its duration, whether its test passed at
/// least twice before with the same code, and whether one of those was no
/// longer than ?2. Each `EXISTS` stops at its first rows.
fn passes_with_history(same_code: &str) -> String {
    format!(
        "SELECT t.display, a.duration_ms, a.test_id,
                EXISTS (SELECT 1 {same_code} LIMIT 1 OFFSET 1),
                EXISTS (SELECT 1 {same_code} AND h.duration_ms <= ?2)
           FROM attempts a JOIN tests t ON t.id = a.test_id
          WHERE a.run_id = ?1 AND a.outcome = 'passed'"
    )
}

/// Which way to read earlier passes with code `code` in `suite`.
fn same_code_passes(store: &Store, code: &str, suite: &str) -> Result<&'static str> {
    let runs: i64 = store.conn().query_row(
        "SELECT COUNT(*) FROM (SELECT 1 FROM runs WHERE code = ?1 AND suite = ?2 LIMIT ?3)",
        params![code, suite, FEW_RUNS_OF_A_CODE + 1],
        |r| r.get(0),
    )?;
    Ok(if runs > FEW_RUNS_OF_A_CODE {
        SAME_CODE_PASSES_BY_TEST
    } else {
        SAME_CODE_PASSES_BY_RUNS
    })
}

/// The first passing result of `run` longer than `limit_ms`, or whose test
/// passed at least twice before with the same code and never faster.
pub fn implausible_pass(store: &Store, run: &str, limit_ms: i64) -> Result<Option<Implausible>> {
    let Some((code, suite)) = store
        .conn()
        .query_row(
            "SELECT code, suite FROM runs WHERE id = ?1",
            params![run],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let same_code = same_code_passes(store, &code, &suite)?;
    let mut stmt = store.conn().prepare(&passes_with_history(same_code))?;
    let rows: Vec<(String, Option<i64>, String, bool, bool)> = stmt
        .query_map(params![run, limit_ms, code, suite], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    for (display, own, test, twice, faster) in rows {
        if let Some(ms) = own.filter(|d| *d > limit_ms) {
            return Ok(Some(Implausible::Own { display, ms }));
        }
        if twice && !faster {
            // Rare: the one test that warns reads its whole same-code history.
            let fastest_ms: i64 = store.conn().query_row(
                &format!(
                    "SELECT MIN(h.duration_ms) FROM (SELECT ?1 AS run_id, ?5 AS test_id) a, {}",
                    same_code.trim_start_matches("FROM ")
                ),
                params![run, limit_ms, code, suite, test],
                |r| r.get(0),
            )?;
            return Ok(Some(Implausible::History {
                display,
                fastest_ms,
            }));
        }
    }
    Ok(None)
}

/// Test ?1's results in finished runs other than ?2, newest result first
/// by the index on (test_id, ts_ms), for `newest_by_creation`: whether each
/// was a skip.
const SKIPPED_LAST_TIME: &str = "SELECT a.ts_ms, r.created_ms, r.id, a.outcome = 'skipped'
       FROM attempts a JOIN runs r ON r.id = a.run_id
      WHERE a.test_id = ?1 AND a.run_id <> ?2 AND r.status = 'finished'
      ORDER BY a.ts_ms DESC";

/// Whether test ?1's result in the latest finished run other than `run`
/// was a skip, and how many results were read to find it.
fn skipped_last_time_read(store: &Store, test_id: &str, run: &str) -> Result<(bool, usize)> {
    let mut stmt = store.conn().prepare(SKIPPED_LAST_TIME)?;
    let (last, read) = newest_by_creation::<bool>(stmt.query(params![test_id, run])?, 1)?;
    Ok((last.first().copied().unwrap_or(false), read))
}

/// A test skipped now that was skipped last time too: its suite does not
/// run it (a medium suite ignoring large tests), it was not switched off.
pub fn skipped_last_time(store: &Store, test_id: &str, run: &str) -> bool {
    skipped_last_time_read(store, test_id, run).is_ok_and(|(skipped, _)| skipped)
}

/// The ids of test ?1 in its suite (`{SAME}` to fill).
const SAME_IDS: &str = "SELECT t2.id FROM tests t1 JOIN tests t2
       ON {SAME}
        -- a Go test seen before its package is known (`(package
        -- pending) #N`) is the qualified test of that name that ran
        -- most recently
        OR (t1.file LIKE '(package pending) #%' AND t1.path = '[]' AND t2.id IN (
              SELECT q.id FROM tests q JOIN attempts qa ON qa.test_id = q.id JOIN runs qr ON qr.id = qa.run_id
              WHERE q.suite = t1.suite AND q.name = t1.name AND q.path <> '[]'
              ORDER BY qr.created_ms DESC LIMIT 1))
     WHERE t1.id = ?1";

/// The results of one test id ?1, newest first by the index on (test_id,
/// ts_ms), with whether each counts for its run (as of run ?2, if given;
/// `IS`, not `=`: without one, `=` gives NULL, not false).
const RESULTS_NEWEST_FIRST: &str = "SELECT a.run_id, a.ts_ms, r.created_ms,
        -- a test cut off by a cancel is no result of it (ADR 0020)
        (r.status = 'finished' OR r.id IS ?2 OR a.outcome <> 'errored'),
        -- a run with no evidence (stale, echoed or impossible results) is no
        -- evidence about any test (round 10: it made a real bug look
        -- flaky)
        (r.id IS ?2 OR NOT EXISTS (SELECT 1 FROM events w WHERE w.run_id = r.id AND w.kind = 'run_warning'
                                  AND w.payload LIKE '%; no evidence about the tests%'))
          AND r.id NOT IN (SELECT run_id FROM forgotten)
          -- labels of a run are as of that run: later runs do not rewrite
          -- them (round 13: 'failed 8x before' on a run that followed 3
          -- failures)
          AND (?2 IS NULL OR r.created_ms <= (SELECT created_ms FROM runs WHERE id = ?2))
   FROM attempts a JOIN runs r ON r.id = a.run_id
  WHERE a.test_id = ?1
  ORDER BY a.ts_ms DESC";

/// The `limit` latest runs (by creation) that count for any of `ids`, and
/// how many results were read to find them. Each id's results are read
/// newest first and merged; a result is recorded after its run was
/// created, so once the next result is older than the `limit`-th run found,
/// no run left can be among them. Reading the whole history, then cutting
/// it to the limit, took most of the time of a run with a long history.
fn latest_counted_runs(
    store: &Store,
    ids: &[String],
    limit: usize,
    current: Option<&str>,
) -> Result<(Vec<String>, usize)> {
    type Row = (String, i64, i64, bool, bool);
    if limit == 0 {
        return Ok((Vec::new(), 0));
    }
    let mut stmts = ids
        .iter()
        .map(|_| store.conn().prepare(RESULTS_NEWEST_FIRST))
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut cursors = stmts
        .iter_mut()
        .zip(ids)
        .map(|(st, id)| st.query(params![id, current]))
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let next = |rows: &mut rusqlite::Rows<'_>| -> Result<Option<Row>> {
        Ok(match rows.next()? {
            Some(r) => Some((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            None => None,
        })
    };
    let mut heads: Vec<Option<Row>> = cursors.iter_mut().map(next).collect::<Result<_>>()?;
    // Run -> creation time, of the runs that count.
    let mut found: BTreeMap<String, i64> = BTreeMap::new();
    let mut read = 0;
    let newest = |found: &BTreeMap<String, i64>| {
        let mut v: Vec<(i64, String)> = found.iter().map(|(r, c)| (*c, r.clone())).collect();
        v.sort_unstable_by(|a, b| b.cmp(a));
        v.truncate(limit);
        v
    };
    while let Some(k) = (0..heads.len())
        .filter(|k| heads[*k].is_some())
        .max_by_key(|k| heads[*k].as_ref().map(|h| h.1))
    {
        let ts = heads[k].as_ref().map_or(i64::MIN, |h| h.1);
        if found.len() >= limit && newest(&found).last().is_some_and(|(c, _)| ts < *c) {
            break;
        }
        if let Some((run, _, created, attempt_counts, run_counts)) = heads[k].take()
            && attempt_counts
            && run_counts
        {
            found.insert(run, created);
        }
        read += 1;
        heads[k] = next(&mut cursors[k])?;
    }
    // A run as of itself is its own latest, though the clock may have
    // stepped back between its creation and its results (`ts < created`).
    if let Some(cur) = current
        && !found.contains_key(cur)
        && let Some(created) = store
            .conn()
            .query_row(
                "SELECT r.created_ms FROM runs r
                  WHERE r.id = ?2 AND r.id NOT IN (SELECT run_id FROM forgotten)
                    AND EXISTS (SELECT 1 FROM attempts a WHERE a.run_id = r.id
                                AND a.test_id IN (SELECT value FROM json_each(?1)))",
                params![serde_json::to_string(ids)?, cur],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
    {
        found.insert(cur.to_owned(), created);
    }
    Ok((newest(&found).into_iter().map(|(_, r)| r).collect(), read))
}

/// The results of the ids ?1 (a JSON array) in the runs ?2 (a JSON array).
const TEST_RUNS: &str = "SELECT a.run_id, r.code, r.created_ms, a.attempt, a.outcome, a.duration_ms, a.message, a.fingerprint, r.env,
        json_extract(r.spec, '$.selection'), a.test_id, a.passed_in_iteration
   FROM attempts a JOIN runs r ON r.id = a.run_id
  WHERE a.test_id IN (SELECT value FROM json_each(?1))
    AND a.run_id IN (SELECT value FROM json_each(?2))
    AND NOT EXISTS (SELECT 1 FROM superseded s WHERE s.run_id = a.run_id AND s.test_id = a.test_id)
    AND (r.status = 'finished' OR r.id = ?3 OR a.outcome <> 'errored')
  ORDER BY r.created_ms DESC, a.run_id, a.attempt ASC";

/// One test's results in its suite, newest first, at most `limit` runs
/// (ADR 0037). Results are the same test when their full names match and
/// their files match (results of unknown place, such as a quiet
/// `cargo test`, match each other), or when one side knows only the bare
/// name (`go test` text output names no package). From a cancelled or aborted run, every completed result counts
/// but the tests it cut off (errored, "did not finish"): a test that fails
/// while the run is being cancelled is recorded as unfinished (ADR 0020), so
/// a failure there finished on its own (round 8); `current` is included.
pub fn test_runs(store: &Store, test_id: &str, limit: usize) -> Result<Vec<TestRun>> {
    test_runs_with(store, test_id, limit, None)
}

pub fn test_runs_with(
    store: &Store,
    test_id: &str,
    limit: usize,
    current: Option<&str>,
) -> Result<Vec<TestRun>> {
    let ids: Vec<String> = store
        .conn()
        .prepare(&same_sql(SAME_IDS))?
        .query_map(params![test_id], |r| r.get(0))?
        .collect::<rusqlite::Result<BTreeSet<String>>>()?
        .into_iter()
        .collect();
    let (runs, _) = latest_counted_runs(store, &ids, limit, current)?;
    let mut stmt = store.conn().prepare(TEST_RUNS)?;
    let rows = stmt.query_map(
        params![
            serde_json::to_string(&ids)?,
            serde_json::to_string(&runs)?,
            current
        ],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, Option<String>>(9)?,
                r.get::<_, String>(10)?,
                r.get::<_, i64>(11)? != 0,
            ))
        },
    )?;
    // A parent run only because its subtest was selected (Go runs the
    // parent of `-run TestX/case`) says nothing about the parent: its pass
    // there made a parent that fails in full runs FLAKY (round 13, Go).
    let leaf = |n: &str| n.rsplit("::").next().unwrap_or(n).to_owned();
    let this: Option<String> = store
        .conn()
        .query_row(
            "SELECT display FROM tests WHERE id = ?1",
            params![test_id],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .map(|d| leaf(&d));
    let mut out: Vec<TestRun> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    let mut had_pass_run = false;
    for row in rows {
        let (
            run,
            code,
            created,
            attempt,
            outcome,
            dur,
            msg,
            fp,
            env,
            selection,
            row_test,
            passed_in_iteration,
        ) = row?;
        // Only its pass says nothing of the parent: a failure there is the
        // parent's too, as its subtest's (round 18: the two disagreed).
        if let (Some(sel), Some(this)) = (&selection, &this)
            && leaf(sel).starts_with(&format!("{this}/"))
            && !Outcome::parse(&outcome).is_some_and(Outcome::is_failure)
        {
            continue;
        }
        let env: BTreeMap<String, String> = serde_json::from_str::<serde_json::Value>(&env)
            .ok()
            .and_then(|v| {
                v["__fingerprint"].as_object().map(|m| {
                    m.iter()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_owned()))
                        .collect()
                })
            })
            .unwrap_or_default();
        let outcome = Outcome::parse(&outcome).unwrap_or(Outcome::Errored);
        match out.last_mut() {
            Some(last) if last.run == run => {
                let earlier_failed = last.outcome.is_failure();
                last.attempts = attempt as u32;
                last.passed_on_retry |= earlier_failed && outcome == Outcome::Passed;
                had_pass_run |= last.outcome == Outcome::Passed || passed_in_iteration;
                last.passed_and_failed = had_pass_run && outcome == Outcome::Failed;
                last.outcome = outcome;
                last.duration_ms = dur.map(|d| d as u64);
                if outcome.is_failure() {
                    // A later attempt that names no cause keeps the earlier
                    // one (a teardown error after the failure).
                    last.message = msg.or(last.message.take());
                    last.fingerprint = fp;
                    ids.pop();
                    ids.push(row_test);
                }
            }
            _ => {
                had_pass_run = outcome == Outcome::Passed;
                ids.push(row_test);
                out.push(TestRun {
                    run,
                    code,
                    created_ms: created as u64,
                    outcome,
                    attempts: attempt as u32,
                    passed_on_retry: false,
                    passed_and_failed: false,
                    duration_ms: dur.map(|d| d as u64),
                    message: if outcome.is_failure() { msg } else { None },
                    fingerprint: fp,
                    env,
                })
            }
        }
    }
    // A failure the framework reported before its message (pytest -v prints
    // the line first, the summary names the cause): the message is in the
    // test's kept output, as the run summary shows it (round 17).
    for (r, id) in out.iter_mut().zip(&ids) {
        if r.outcome.is_failure() && r.message.is_none() {
            r.message = crate::output::failure_message(store, &r.run, id);
        }
    }
    Ok(out)
}

pub fn stats(store: &Store, test_id: &str, window: usize) -> Result<Option<TestStats>> {
    stats_with(store, test_id, window, None, true)
}

/// Of the counted runs of test ?1 (a JSON array, ?3), those whose notes say
/// passes were not recorded (?2): only their notes are read, by the index on
/// run notes, not every event of every run the test ever ran in.
const QUIET_RUNS: &str =
    "SELECT DISTINCT a.run_id FROM attempts a JOIN events e ON e.run_id = a.run_id
      WHERE a.test_id = ?1 AND a.run_id IN (SELECT value FROM json_each(?3))
        AND e.kind = 'run_note'
        AND json_extract(e.payload, '$.message') LIKE '%' || ?2 || '%'";

/// With `detail`, also its size and the runs cut short while it ran: both
/// read every run of the test, and the checks made while a run is recorded
/// and summarised (flakiness, failure labels) need neither.
fn stats_with(
    store: &Store,
    test_id: &str,
    window: usize,
    current: Option<&str>,
    detail: bool,
) -> Result<Option<TestStats>> {
    let meta: Option<(String, String, Option<String>)> = store
        .conn()
        .query_row(
            "SELECT display, suite, file FROM tests WHERE id = ?1",
            params![test_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok();
    let Some((display, suite, file)) = meta else {
        return Ok(None);
    };
    let place = Names::new(store).place(&display, file.as_deref());
    let recent = test_runs_with(store, test_id, window, current)?;
    let counted: Vec<&TestRun> = recent
        .iter()
        .filter(|r| r.outcome != Outcome::Skipped)
        .collect();
    let failures = counted.iter().filter(|r| r.outcome.is_failure()).count();
    let transitions = counted
        .windows(2)
        .filter(|w| w[0].outcome.is_failure() != w[1].outcome.is_failure())
        .count();
    // A flip is flaky only on the same code in the same environment: a test
    // that fails only when a variable is set is environment-dependent, not
    // flaky (round 11). Runs recorded before the fingerprint share "".
    let env_key = |r: &TestRun| {
        r.env
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut by_code: BTreeMap<(&str, String), BTreeSet<bool>> = BTreeMap::new();
    // Outside git the code version is unknown: two runs there are never
    // "the same code" (round 12: a fix in a project without git was
    // called a flaky flip).
    for r in counted.iter().filter(|r| r.code != "nogit") {
        let e = by_code.entry((r.code.as_str(), env_key(r))).or_default();
        e.insert(r.outcome.is_failure());
        // Passed and failed within the one run: both results on this code.
        if r.passed_and_failed {
            e.insert(false);
        }
    }
    // Code versions, not (code, environment) pairs: one code that flipped
    // in two environments is one (round 14: "2 code version(s)" for one).
    let flips = by_code
        .iter()
        .filter(|(_, s)| s.len() == 2)
        .map(|((code, _), _)| *code)
        .collect::<BTreeSet<_>>()
        .len();
    // Same code, opposite results, different environments: name the
    // variables that differ between a pass and a failure.
    // Evidence on both sides (ADR 0035 section 2): a variable differs between
    // at least two passes and at least two failures on the same code. One
    // failure that happened to coincide with a variable is chance (the test
    // may fail at random), and one pass may be anything else.
    // Each side maps a run to the variable's value in it (None: unset). The
    // values of passes and of failures must not overlap, and one side must
    // repeat a value: a setting, not a per-run counter.
    type Side<'a> = BTreeMap<&'a str, Option<&'a str>>;
    let mut sides: BTreeMap<&str, (Side, Side)> = BTreeMap::new();
    if flips == 0 {
        for p in counted.iter().filter(|r| r.outcome == Outcome::Passed) {
            for f in counted
                .iter()
                .filter(|r| r.outcome.is_failure() && r.code == p.code && r.code != "nogit")
            {
                for k in p.env.keys().chain(f.env.keys()) {
                    if p.env.get(k) != f.env.get(k) {
                        let e = sides.entry(k.as_str()).or_default();
                        e.0.insert(p.run.as_str(), p.env.get(k).map(String::as_str));
                        e.1.insert(f.run.as_str(), f.env.get(k).map(String::as_str));
                    }
                }
            }
        }
    }
    let env_dependent: BTreeSet<String> = sides
        .into_iter()
        .filter(|(_, (passes, fails))| {
            fn values<'a>(side: &Side<'a>) -> BTreeSet<Option<&'a str>> {
                side.values().copied().collect()
            }
            let (pass_values, fail_values) = (values(passes), values(fails));
            passes.len() >= 2
                && fails.len() >= 2
                && pass_values.is_disjoint(&fail_values)
                && (pass_values.len() < passes.len() || fail_values.len() < fails.len())
        })
        .map(|(k, _)| k.to_owned())
        .collect();
    let retry = recent.iter().filter(|r| r.passed_on_retry).count();
    let mixed = recent.iter().filter(|r| r.passed_and_failed).count();
    // A test that failed its last 3 runs in a row is failing now, whatever
    // its past: "known flaky" must not hide a real break (round 9: an
    // environment-dependent test, once flipped, was dismissed for good).
    //
    // How long a streak must be depends on how often the test fails: a coin
    // flip fails 3 times in a row 1 run in 8 (round 10). The streak must be
    // one the test's own failure rate makes unlikely by chance (under 1%).
    let streak = counted
        .iter()
        .take_while(|r| r.outcome.is_failure() && !r.passed_on_retry)
        .count();
    // Its failure rate before the streak: the streak must not explain itself.
    let before = &counted[streak.min(counted.len())..];
    let rate = if before.is_empty() {
        0.0
    } else {
        before.iter().filter(|r| r.outcome.is_failure()).count() as f64 / before.len() as f64
    };
    let needed = if rate <= 0.0 || rate >= 1.0 {
        3
    } else {
        ((0.01f64).ln() / rate.ln()).ceil().max(3.0) as usize
    };
    // Only a test history calls flaky can be "failing now" instead; one that
    // never passed has simply not passed yet (round 11).
    // And on enough history for the rate to mean something: one earlier
    // pass and three failures is a thin record (round 15: "failing now",
    // then it passed again).
    let failing_now = streak >= needed
        && counted.len() >= FAILING_NOW_MIN_RUNS
        && (retry > 0 || flips > 0 || mixed > 0);
    let mut durations: Vec<u64> = recent
        .iter()
        .filter(|r| r.outcome == Outcome::Passed)
        .filter_map(|r| r.duration_ms)
        .collect();
    durations.sort_unstable();
    let last_passed = recent
        .iter()
        .find(|r| r.outcome == Outcome::Passed)
        .map(|r| (r.run.clone(), r.code.clone()));
    // Runs whose output hid passing tests (quiet output): the run notes say
    // so, and their failure rate counts failures only.
    let mut stmt = store.conn().prepare(QUIET_RUNS)?;
    let quiet: BTreeSet<String> = stmt
        .query_map(
            params![
                test_id,
                crate::model::PASSES_NOT_RECORDED,
                serde_json::to_string(&counted.iter().map(|r| &r.run).collect::<Vec<_>>())?
            ],
            |r| r.get(0),
        )?
        .filter_map(|r| r.ok())
        .collect();
    let passes_unseen = counted.iter().filter(|r| quiet.contains(&r.run)).count();
    let suite_command = suite_command(store, &suite)?;
    Ok(Some(TestStats {
        test_id: test_id.to_owned(),
        display,
        place,
        suite,
        suite_command,
        aliases: Vec::new(),
        runs: counted.len(),
        failures,
        failure_rate: if counted.is_empty() {
            0.0
        } else {
            failures as f64 / counted.len() as f64
        },
        transitions,
        passed_on_retry: retry,
        flips_on_same_code: flips,
        flaky: (retry > 0 || flips > 0 || mixed > 0) && !failing_now,
        env_dependent: env_dependent.into_iter().take(5).collect(),
        failing_now,
        passes_unseen,
        size: if detail {
            observed_size(store, test_id)?
        } else {
            None
        },
        p50_ms: percentile(&durations, 50.0),
        p95_ms: percentile(&durations, 95.0),
        last_passed,
        recent,
        cut_short: if detail {
            cut_short_runs(store, test_id)?
        } else {
            Vec::new()
        },
    }))
}

/// The command of an ad hoc suite (named by a hash of it), from its latest run.
fn suite_command(store: &Store, suite: &str) -> Result<Option<String>> {
    if !suite.starts_with("cmd:") {
        return Ok(None);
    }
    let spec: Option<String> = store
        .conn()
        .query_row(
            "SELECT spec FROM runs WHERE suite = ?1 ORDER BY created_ms DESC LIMIT 1",
            params![suite],
            |r| r.get(0),
        )
        .optional()?;
    Ok(spec
        .and_then(|s| serde_json::from_str::<crate::config::RunSpec>(&s).ok())
        .map(|s| s.command.display()))
}

/// Tests whose display name contains `query`, optionally in one suite.
pub fn find_tests(
    store: &Store,
    query: &str,
    suite: Option<&str>,
) -> Result<Vec<(String, String, String)>> {
    let mut stmt = store.conn().prepare(
        "SELECT id, display, suite FROM tests
         WHERE instr(display, ?1) > 0 AND (?2 IS NULL OR suite = ?2)
           AND id NOT IN (SELECT test_id FROM superseded)
           -- a Go test of a run still going, under its provisional name,
           -- is listed once, under the package it ran in before
           AND NOT (COALESCE(file, '') LIKE '(package pending) #%' AND EXISTS (
                SELECT 1 FROM tests q WHERE q.suite = tests.suite AND q.name = tests.name AND q.path <> '[]'))
         ORDER BY (display = ?1) DESC, length(display) ASC LIMIT 50",
    )?;
    let rows = stmt.query_map(params![query, suite], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Ids of every test that shares one history with `test_id` (ADR 0018).
pub fn shared_ids(store: &Store, test_id: &str) -> Result<Vec<String>> {
    let mut stmt = store.conn().prepare(&same_sql(
        "SELECT t2.id FROM tests t1 JOIN tests t2
           ON {SAME}
         WHERE t1.id = ?1",
    ))?;
    let ids = stmt
        .query_map(params![test_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

/// Of several test ids, the one with the most recent attempt.
pub fn most_recent(store: &Store, candidates: &[(String, String, String)]) -> Result<String> {
    let mut best = (
        0i64,
        candidates.first().map(|c| c.0.clone()).unwrap_or_default(),
    );
    for (id, _, _) in candidates {
        let ts: Option<i64> = store.conn().query_row(
            "SELECT MAX(ts_ms) FROM attempts WHERE test_id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        if ts.unwrap_or(0) > best.0 {
            best = (ts.unwrap_or(0), id.clone());
        }
    }
    Ok(best.1)
}

/// Flaky tests among those seen in the last `runs` runs of their suite,
/// with their size and the runs cut short while they ran.
pub fn flaky(store: &Store, suite: Option<&str>, window: usize) -> Result<Vec<TestStats>> {
    flaky_of(
        store,
        flaky_candidates(store, suite, None)?,
        window,
        None,
        true,
    )
}

/// Every run ends with this query, for its suite (`?1`): it reads that
/// suite's tests and their failing attempts by index, not every attempt
/// (or every failure, of every suite) ever recorded. Without a suite, all
/// failures.
const FLAKY_CANDIDATES_IN_SUITE: &str =
    "SELECT DISTINCT t.id FROM tests t CROSS JOIN attempts a ON a.test_id = t.id
      WHERE t.suite = ?1 AND a.outcome IN ('failed','errored')
        AND NOT EXISTS (SELECT 1 FROM superseded s
                        WHERE s.run_id = a.run_id AND s.test_id = a.test_id)
        AND (?2 IS NULL OR NOT EXISTS (SELECT 1 FROM attempts x
                                       WHERE x.run_id = ?2 AND x.test_id = t.id))";
const FLAKY_CANDIDATES: &str =
    "SELECT DISTINCT t.id FROM tests t JOIN attempts a ON a.test_id = t.id
      WHERE ?1 IS NULL AND a.outcome IN ('failed','errored')
        AND NOT EXISTS (SELECT 1 FROM superseded s
                        WHERE s.run_id = a.run_id AND s.test_id = a.test_id)
        AND (?2 IS NULL OR NOT EXISTS (SELECT 1 FROM attempts x
                                       WHERE x.run_id = ?2 AND x.test_id = t.id))";

/// Tests that failed somewhere, whose history is worth reading for flakiness.
/// A flip counts within one suite (ADR 0037). A failure of a provisional name whose package was
/// learned later (superseded in that run) is the qualified test's, which
/// history shows (round 18); but a test superseded in one run is still its
/// own where it failed unsuperseded in another.
/// With `not_in`, tests that ran in that run are left out.
fn flaky_candidates(
    store: &Store,
    suite: Option<&str>,
    not_in: Option<&str>,
) -> Result<Vec<String>> {
    let mut stmt = store.conn().prepare(if suite.is_some() {
        FLAKY_CANDIDATES_IN_SUITE
    } else {
        FLAKY_CANDIDATES
    })?;
    Ok(stmt
        .query_map(params![suite, not_in], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Flaky tests of a suite that did not run in `run`: only those are
/// computed (a run with thousands of failures computed the history of each
/// to find none of them left out). Without size or cut-short detail.
pub fn flaky_not_in(
    store: &Store,
    suite: &str,
    window: usize,
    run: &str,
) -> Result<Vec<TestStats>> {
    flaky_of(
        store,
        flaky_candidates(store, Some(suite), Some(run))?,
        window,
        None,
        false,
    )
}

/// Tests flaky as of run `as_of` (its history up to it, its own result
/// included): a run's labels do not change when later runs come in.
/// Without size or cut-short detail: runs are summarised with this.
pub fn flaky_as_of(
    store: &Store,
    suite: Option<&str>,
    window: usize,
    as_of: Option<&str>,
) -> Result<Vec<TestStats>> {
    flaky_of(
        store,
        flaky_candidates(store, suite, None)?,
        window,
        as_of,
        false,
    )
}

fn flaky_of(
    store: &Store,
    ids: Vec<String>,
    window: usize,
    as_of: Option<&str>,
    detail: bool,
) -> Result<Vec<TestStats>> {
    let mut out: Vec<TestStats> = Vec::new();
    for id in ids {
        if let Some(s) = stats_with(store, &id, window, as_of, detail)?
            && s.flaky
        {
            // One test seen as a bare and as a qualified name is one row
            // of its suite: the qualified name shows.
            if let Some(o) = out.iter_mut().find(|o| {
                o.suite == s.suite && o.place == s.place && same_test_name(&o.display, &s.display)
            }) {
                if o.display != s.display {
                    if s.display.len() > o.display.len() {
                        let old = std::mem::replace(&mut o.display, s.display.clone());
                        o.aliases.push(old);
                    } else {
                        o.aliases.push(s.display.clone());
                    }
                }
                continue;
            }
            out.push(s);
        }
    }
    out.sort_by(|a, b| b.failure_rate.total_cmp(&a.failure_rate));
    Ok(out)
}

/// A test's size from what it used (ADR 0025).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SizeView {
    /// Decided: medium or large as soon as seen, small after
    /// `SMALL_AFTER` attributed runs that saw nothing more.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<crate::config::Size>,
    /// When nothing could be attributed: the largest size of the runs it
    /// was in, an upper bound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at_most: Option<crate::config::Size>,
    /// What the agent reads: the size and why.
    pub label: String,
}

/// Runs of history a test needs before a streak of failures overrides its
/// flakiness.
pub const FAILING_NOW_MIN_RUNS: usize = 5;

/// Attributed runs that must all show one process and no socket before a
/// test is called small (ADR 0025 §5): sampling can miss what is brief.
pub const SMALL_AFTER: usize = 3;

pub fn observed_size(store: &Store, test_id: &str) -> Result<Option<SizeView>> {
    use crate::config::Size;
    // Only finished runs are evidence (ADR 0026 §6): not cancelled or
    // aborted ones, not forgotten ones.
    let mut stmt = store.conn().prepare(
        "SELECT s.size, s.evidence FROM test_sizes s JOIN runs r ON r.id = s.run_id
          WHERE s.test_id = ?1 AND r.status = 'finished'
            AND s.run_id NOT IN (SELECT run_id FROM forgotten)",
    )?;
    let attributed: Vec<(Size, String)> = stmt
        .query_map(params![test_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get(1)?))
        })?
        .filter_map(|r| r.ok())
        .filter_map(|(s, e)| Some((Size::parse(&s)?, e)))
        .collect();
    // Runs that ran the test but could not isolate it: their test phase
    // decides (ADR 0026 §2).
    let mut stmt = store.conn().prepare(
        "SELECT json_extract(e.payload, '$.size'), json_extract(e.payload, '$.evidence')
           FROM events e JOIN runs r ON r.id = e.run_id
          WHERE e.kind = 'run_size' AND r.status = 'finished'
            AND e.run_id IN (SELECT run_id FROM attempts WHERE test_id = ?1 AND outcome <> 'skipped')
            AND e.run_id NOT IN (SELECT run_id FROM test_sizes WHERE test_id = ?1)
            AND e.run_id NOT IN (SELECT run_id FROM forgotten)",
    )?;
    let by_run: Vec<(Size, String)> = stmt
        .query_map(params![test_id], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
            ))
        })?
        .filter_map(|r| r.ok())
        .filter_map(|(s, e)| Some((Size::parse(&s?)?, e.unwrap_or_default())))
        .collect();
    if let Some((size, evidence)) = attributed
        .iter()
        .filter(|(s, _)| *s > Size::Small)
        .max_by_key(|(s, _)| *s)
    {
        return Ok(Some(SizeView {
            size: Some(*size),
            at_most: None,
            label: format!("{} ({evidence})", size.as_str()),
        }));
    }
    let small = attributed.len() + by_run.iter().filter(|(s, _)| *s == Size::Small).count();
    let bound = by_run
        .iter()
        .filter(|(s, _)| *s > Size::Small)
        .max_by_key(|(s, _)| *s);
    if small >= SMALL_AFTER {
        return Ok(Some(SizeView {
            size: Some(Size::Small),
            at_most: None,
            label: format!("small (no other process or socket seen, in {small} runs)"),
        }));
    }
    if let Some((b, evidence)) = bound {
        return Ok(Some(SizeView {
            size: None,
            at_most: Some(*b),
            label: format!(
                "{} or less (never seen on its own, and its run {evidence})",
                b.as_str()
            ),
        }));
    }
    if small > 0 {
        // Runs that ran it but left no sample (a `--select` run of one fast
        // test is shorter than one) are no evidence either way (ADR 0026 §4):
        // say so instead of leaving them out of the count unexplained.
        let unsampled: i64 = store.conn().query_row(
            "SELECT COUNT(DISTINCT a.run_id) FROM attempts a JOIN runs r ON r.id = a.run_id
              WHERE a.test_id = ?1 AND a.outcome <> 'skipped' AND r.status = 'finished'
                AND a.run_id NOT IN (SELECT run_id FROM forgotten)
                AND a.run_id NOT IN (SELECT run_id FROM test_sizes WHERE test_id = ?1)
                AND a.run_id NOT IN (SELECT run_id FROM events WHERE kind = 'run_size')",
            params![test_id],
            |r| r.get(0),
        )?;
        let unsampled = if unsampled > 0 {
            format!("; {unsampled} other run(s) left no size sample")
        } else {
            String::new()
        };
        return Ok(Some(SizeView {
            size: None,
            at_most: None,
            // "1 of 3 runs" next to a history of 12 runs read as a
            // miscount (round 14): it is the evidence so far, of what is
            // needed.
            label: format!(
                "small? (nothing more seen in {small} run(s) that could show it{unsampled}; {SMALL_AFTER} needed)"
            ),
        }));
    }
    // Its runs went through a container client: what the tests use is out
    // of sight, and no amount of sampling will change that (round 15).
    let client: Option<(String, Option<String>)> = store
        .conn()
        .query_row(
            "SELECT json_extract(e.payload, '$.message'), json_extract(r.spec, '$.size')
               FROM events e JOIN runs r ON r.id = e.run_id
              WHERE e.kind = 'run_note' AND r.status = 'finished'
                AND json_extract(e.payload, '$.message') LIKE 'the tests ran through `%'
                AND e.run_id IN (SELECT run_id FROM attempts WHERE test_id = ?1)
                AND e.run_id NOT IN (SELECT run_id FROM forgotten)
              -- a run whose suite declared a size is preferred
              ORDER BY json_extract(r.spec, '$.size') IS NULL, r.created_ms DESC
              LIMIT 1",
            params![test_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((note, declared)) = client {
        let name = note.split('`').nth(1).unwrap_or("a container client");
        // What cannot be observed can still be declared: report it as such
        // (round 16: `size = "small"` on the suite still read "unknown").
        let declared = declared.as_deref().and_then(|d| match d {
            "small" => Some(Size::Small),
            "medium" => Some(Size::Medium),
            "large" => Some(Size::Large),
            _ => None,
        });
        if let Some(size) = declared {
            return Ok(Some(SizeView {
                size: Some(size),
                at_most: None,
                label: format!(
                    "{} (declared; out of sight in {name}, so not observed)",
                    size.as_str()
                ),
            }));
        }
        return Ok(Some(SizeView {
            size: None,
            at_most: None,
            label: format!(
                "unknown (ran through {name}: out of sight, so its size cannot be observed; declare it with `size = \"small\"` (or medium, large) under `[suite.<name>]` in prova.toml)"
            ),
        }));
    }
    Ok(None)
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SizeReport {
    pub total: usize,
    pub small: usize,
    pub medium: usize,
    pub large: usize,
    /// Not yet decided: not attributed, or small in fewer runs than needed.
    pub unknown: usize,
    /// Of the unknown, those seen small in fewer runs than needed.
    pub small_so_far: usize,
    /// Of the unknown, those whose runs went through a container client:
    /// their size cannot be observed, only declared.
    pub out_of_sight: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Medium and large tests with what made them so: (test, label).
    pub larger: Vec<(String, String)>,
    /// Every test with its size label, or "unknown" (round 12: counts
    /// without names could not be checked).
    pub tests: Vec<(String, String)>,
}

pub fn sizes(store: &Store, suite: Option<&str>) -> Result<SizeReport> {
    use crate::config::Size;
    let mut stmt = store.conn().prepare(
        "SELECT id, display, file, suite FROM tests WHERE (?1 IS NULL OR suite = ?1) ORDER BY display",
    )?;
    let rows: Vec<(String, String, Option<String>, String)> = stmt
        .query_map(params![suite], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let names = Names::new(store);
    // One test of one suite, one count (ADR 0037); a bare and a qualified
    // name of one suite's test count once, the most decided view winning.
    let mut views: BTreeMap<(String, String), Option<SizeView>> = BTreeMap::new();
    for (id, display, file, suite) in rows {
        let view = observed_size(store, &id)?;
        let e = views
            .entry((names.name(&display, file.as_deref()), suite))
            .or_insert(None);
        let better = match (&*e, &view) {
            (None, Some(_)) => true,
            (Some(old), Some(new)) => new.size > old.size,
            _ => false,
        };
        if better {
            *e = view;
        }
    }
    let mut r = SizeReport::default();
    // A name shows its suite only where several suites hold it.
    let mut suites_of: BTreeMap<&str, usize> = BTreeMap::new();
    for (name, _) in views.keys() {
        *suites_of.entry(name).or_default() += 1;
    }
    let shown: BTreeMap<(String, String), String> = views
        .keys()
        .map(|(name, suite)| {
            let label = if suites_of[name.as_str()] > 1 {
                format!("{name} (suite {suite})")
            } else {
                name.clone()
            };
            ((name.clone(), suite.clone()), label)
        })
        .collect();
    for (key, view) in views {
        let display = shown[&key].clone();
        match view.as_ref().and_then(|v| v.size) {
            Some(Size::Small) => r.small += 1,
            Some(Size::Medium) => r.medium += 1,
            Some(Size::Large) => r.large += 1,
            None => {
                r.unknown += 1;
                if view.as_ref().is_some_and(|v| v.label.starts_with("small?")) {
                    r.small_so_far += 1;
                }
                if view
                    .as_ref()
                    .is_some_and(|v| v.label.starts_with("unknown (ran through"))
                {
                    r.out_of_sight += 1;
                }
            }
        }
        if let Some(v) = &view
            && matches!(v.size, Some(Size::Medium | Size::Large))
        {
            r.larger.push((display.clone(), v.label.clone()));
        }
        r.tests.push((
            display,
            view.map_or_else(|| "unknown".to_owned(), |v| v.label),
        ));
    }
    r.total = r.small + r.medium + r.large + r.unknown;
    r.larger
        .sort_by_key(|(_, l)| std::cmp::Reverse(l.starts_with("large")));
    // Small takes several runs to establish, medium one: count tests seen
    // small so far, or the share is too low early on.
    let small = r.small + r.small_so_far;
    let seen = small + r.medium + r.large;
    if seen >= 10 && (small as f64) < 0.6 * seen as f64 {
        r.warning = Some(format!(
            "only {:.0}% of the tests with an observed size are small; aim for most tests to be small (rough guide 80/15/5)",
            100.0 * small as f64 / seen as f64
        ));
    }
    Ok(r)
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RunDiff {
    pub base: String,
    pub head: String,
    pub newly_failing: Vec<String>,
    pub fixed: Vec<String>,
    pub still_failing: Vec<String>,
    /// Known flaky tests whose result changed: neither fixed nor broken by
    /// the change (round 7: a flaky pass was listed as "fixed").
    pub flaky: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// (test, base ms, head ms) where head is >50% and >100ms slower.
    pub slower: Vec<(String, u64, u64)>,
    /// The runs are of different suites or levels: a test one did not
    /// print is not one the other dropped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// A run's final outcome per test, by name and place (two binaries' tests
/// of one name are two entries).
fn final_outcomes(store: &Store, run: &str) -> Result<BTreeMap<String, (Outcome, Option<u64>)>> {
    let mut stmt = store.conn().prepare(
        "SELECT t.display, a.outcome, a.duration_ms, t.file FROM attempts a JOIN tests t ON t.id = a.test_id
         WHERE a.run_id = ?1
           AND NOT EXISTS (SELECT 1 FROM superseded s WHERE s.run_id = a.run_id AND s.test_id = a.test_id)
         ORDER BY a.attempt",
    )?;
    let rows = stmt.query_map(params![run], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<i64>>(2)?,
            r.get::<_, Option<String>>(3)?,
        ))
    })?;
    let names = Names::new(store);
    let mut m = BTreeMap::new();
    for row in rows {
        let (display, o, d, file) = row?;
        let name = names.name(&display, file.as_deref());
        m.insert(
            name,
            (
                Outcome::parse(&o).unwrap_or(Outcome::Errored),
                d.map(|v| v as u64),
            ),
        );
    }
    Ok(m)
}

pub fn diff(store: &Store, base: &str, head: &str) -> Result<RunDiff> {
    let a = final_outcomes(store, base)?;
    let b = final_outcomes(store, head)?;
    let mut d = RunDiff {
        base: base.into(),
        head: head.into(),
        ..RunDiff::default()
    };
    for (name, (ob, db)) in &b {
        match a.get(name) {
            None => d.added.push(name.clone()),
            Some((oa, da)) => {
                match (oa.is_failure(), ob.is_failure()) {
                    (false, true) => d.newly_failing.push(name.clone()),
                    (true, false) if *ob == Outcome::Passed => d.fixed.push(name.clone()),
                    (true, true) => d.still_failing.push(name.clone()),
                    _ => {}
                }
                if let (Some(x), Some(y)) = (da, db)
                    && *y > x + 100
                    && *y * 2 > x * 3
                {
                    d.slower.push((name.clone(), *x, *y));
                }
            }
        }
    }
    d.removed = a.keys().filter(|k| !b.contains_key(*k)).cloned().collect();
    let (rb, rh) = (store.run(base)?, store.run(head)?);
    let mut why = Vec::new();
    if rb.suite != rh.suite {
        why.push(format!("different suites ({}, {})", rb.suite, rh.suite));
    }
    if rb.level != rh.level {
        why.push("different levels of detail".to_owned());
    }
    if !why.is_empty() {
        d.warning = Some(format!(
            "the runs are of {}: a test one did not print shows as added or not visible, not as removed",
            why.join(" and ")
        ));
    }
    if !d.fixed.is_empty() || !d.newly_failing.is_empty() {
        let names = Names::new(store);
        // Flaky in the suite of these runs: another suite's flips are no evidence.
        let known: Vec<String> = flaky(store, Some(&rh.suite), 50)?
            .into_iter()
            .map(|s| names.name(&s.display, s.place.as_deref()))
            .collect();
        for list in [&mut d.fixed, &mut d.newly_failing] {
            list.retain(|t| {
                let f = known.contains(t);
                if f {
                    d.flaky.push(t.clone());
                }
                !f
            });
        }
    }
    Ok(d)
}

/// What history says about one failing test in a run.
#[derive(Debug, Clone, Serialize)]
pub struct FailureContext {
    /// No earlier result of this test in its suite (ADR 0037): it cannot be
    /// called new or old yet.
    pub first_seen: bool,
    /// Earlier runs where this test failed with the same fingerprint.
    pub seen_before: usize,
    /// Earlier runs where it failed, whatever the message.
    pub failed_before: usize,
    /// It passed in an earlier finished run.
    pub passed_before: bool,
    /// How many earlier results of this test passed: a "new failure"
    /// after one pass is thin evidence (round 12).
    #[serde(default)]
    pub passes_before: usize,
    /// Failed its last 3 runs in a row (this one included): no flaky hint.
    #[serde(default)]
    pub failing_now: bool,
    /// Its suite's output hides passing tests (quiet output): "has not
    /// passed yet" would only mean none was shown.
    #[serde(default)]
    pub passes_unseen: bool,
    /// Passed with a different environment on this code: these variables.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub env_dependent: Vec<String>,
    /// This run was cancelled or aborted: its failures are no evidence
    /// about the code (a killed test reports FAIL), so no label applies.
    pub run_cut_short: bool,
    pub flaky: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_passed_code: Option<String>,
    /// The whole suite passed before on exactly this code: the failure is
    /// likely flaky even when per-test history is incomplete.
    pub suite_passed_on_same_code: bool,
}

pub fn failure_context(store: &Store, test_id: &str, run: &str) -> Result<Option<FailureContext>> {
    let Some(s) = stats_with(store, test_id, 50, Some(run), false)? else {
        return Ok(None);
    };
    // Flakiness counts this run's own result too, so the label shown live
    // and the one in the final summary agree (round 7: "new failure" live,
    // FLAKY at the end). A run cut short is answered before this is used.
    let flaky = s.flaky;
    let this = s.recent.iter().find(|r| r.run == run);
    let first_seen = !s.recent.iter().any(|r| r.run != run);
    // Only a test the cut cut off is no evidence; one that failed before
    // the cancel failed on its own (round 8).
    let run_cut_short = matches!(
        store.run(run)?.status,
        crate::model::Status::Cancelled | crate::model::Status::Aborted
    ) && this.is_some_and(|r| r.outcome == crate::model::Outcome::Errored);
    let fp = this.and_then(|r| r.fingerprint.clone());
    let seen_before = s
        .recent
        .iter()
        .filter(|r| r.run != run && r.outcome.is_failure() && fp.is_some() && r.fingerprint == fp)
        .count();
    let last_passed_code = s
        .recent
        .iter()
        .find(|r| r.run != run && r.outcome == Outcome::Passed)
        .map(|r| r.code.clone());
    let failed_before = s
        .recent
        .iter()
        .filter(|r| r.run != run && r.outcome.is_failure())
        .count();
    let passed_before = last_passed_code.is_some();
    let passes_before = s
        .recent
        .iter()
        .filter(|r| r.run != run && r.outcome == Outcome::Passed)
        .count();
    Ok(Some(FailureContext {
        first_seen,
        seen_before,
        failed_before,
        passed_before,
        passes_before,
        run_cut_short,
        failing_now: s.failing_now,
        passes_unseen: s.passes_unseen > 0,
        env_dependent: s.env_dependent.clone(),
        flaky,
        last_passed_code,
        suite_passed_on_same_code: false,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TestKey;

    /// A store with one finished run per `(code, [(key, outcome)])`.
    fn store_with(runs: &[(&str, Vec<(TestKey, Outcome)>)]) -> Store {
        store_with_ms(runs, |_| 5)
    }

    /// `store_with`, the test of run `i` taking `ms(i)`.
    fn store_with_ms(runs: &[(&str, Vec<(TestKey, Outcome)>)], ms: impl Fn(usize) -> u64) -> Store {
        let runs: Vec<_> = runs
            .iter()
            .map(|(c, r)| (*c, serde_json::json!({}), r.clone()))
            .collect();
        store_in_envs(&runs, ms, Vec::new())
    }

    /// A run: its code, its environment fingerprint, and its results.
    type EnvRun<'a> = (&'a str, serde_json::Value, Vec<(TestKey, Outcome)>);

    /// `store_with_ms`, run `i` recorded with its own environment fingerprint.
    fn store_in_envs(
        runs: &[EnvRun<'_>],
        ms: impl Fn(usize) -> u64,
        extra: Vec<(usize, crate::model::EventKind)>,
    ) -> Store {
        use crate::model::{EVENT_VERSION, Event, EventKind, Status};
        let d = std::env::temp_dir().join(format!(
            "prova-analysis-{}-{}",
            std::process::id(),
            crate::ids::new_run_id()
        ));
        std::fs::create_dir_all(&d).unwrap();
        let s = Store::open_dir(&d, &d.join(".prova")).unwrap();
        let v = serde_json::json!({});
        for (i, (code, env, results)) in runs.iter().enumerate() {
            let id = format!("r{i}");
            let ts = 10 + i as u64 * 10;
            s.create_run(&crate::store::NewRun {
                id: &id,
                suite: "s",
                spec: &v,
                cwd: "/",
                code,
                env,
                machine: &v,
                origin: &v,
                created_ms: ts,
            })
            .unwrap();
            s.mark_started(&id, 1, ts + 1).unwrap();
            let mut events = vec![Event {
                v: EVENT_VERSION,
                run: id.clone(),
                seq: 1,
                ts_ms: ts + 1,
                kind: EventKind::RunStarted { pid: 1 },
            }];
            for (n, (key, outcome)) in results.iter().enumerate() {
                events.push(Event {
                    v: EVENT_VERSION,
                    run: id.clone(),
                    seq: 2 + n as u64,
                    ts_ms: ts + 2,
                    kind: EventKind::TestFinished {
                        test: key.clone(),
                        attempt: 1,
                        outcome: *outcome,
                        duration_ms: Some(ms(i)),
                        // What a test cut off by a cancel is recorded with.
                        message: (*outcome == Outcome::Errored)
                            .then(|| "test did not finish before the run ended".to_owned()),
                        source: crate::model::Level::Recognized,
                        subtest: false,
                        passed_in_iteration: false,
                    },
                });
            }
            for (n, (_, kind)) in extra.iter().enumerate().filter(|(_, (r, _))| *r == i) {
                events.push(Event {
                    v: EVENT_VERSION,
                    run: id.clone(),
                    seq: 50 + n as u64,
                    ts_ms: ts + 3,
                    kind: kind.clone(),
                });
            }
            s.append_events(&events).unwrap();
            s.finish_run(
                &id,
                100,
                ts + 5,
                // A run with a test cut off was cancelled.
                if results.iter().any(|r| r.1 == Outcome::Errored) {
                    Status::Cancelled
                } else {
                    Status::Finished
                },
                Some(Outcome::Passed),
                Some(0),
                None,
                vec![],
                None,
            )
            .unwrap();
        }
        s
    }

    /// Release-candidate acceptance: a test run alone in 10 `--select` runs
    /// read "nothing more seen in 2 run(s)": the runs too short to sample
    /// were not told apart from runs that could have shown more (ADR 0026 §4).
    #[test]
    fn size_says_how_many_runs_were_too_short_to_sample() {
        let k = TestKey::new(vec![], "TestClock");
        let runs: Vec<_> = (0..4)
            .map(|_| ("tree:a", vec![(k.clone(), Outcome::Passed)]))
            .collect();
        let runs: Vec<_> = runs
            .iter()
            .map(|(c, r)| (*c, serde_json::json!({}), r.clone()))
            .collect();
        let sized = crate::model::EventKind::TestSize {
            test: k.clone(),
            attempt: 1,
            size: crate::config::Size::Small,
            evidence: "no other process or socket seen".into(),
        };
        let s = store_in_envs(&runs, |_| 5, vec![(0, sized)]);
        let id = crate::store::test_id("s", &k);
        let label = observed_size(&s, &id).unwrap().unwrap().label;
        assert!(label.contains("nothing more seen in 1 run(s)"), "{label}");
        assert!(
            label.contains("3 other run(s) left no size sample"),
            "{label}"
        );
    }

    /// Release-candidate acceptance: with quiet output only failures are
    /// recorded, and "1 runs with a result, 1 failed (100%)" read as a rate.
    #[test]
    fn runs_whose_passes_are_not_recorded_are_counted() {
        let k = TestKey::new(vec![], "TestClock");
        let runs = [
            (
                "tree:a",
                serde_json::json!({}),
                vec![(k.clone(), Outcome::Failed)],
            ),
            (
                "tree:b",
                serde_json::json!({}),
                vec![(k.clone(), Outcome::Failed)],
            ),
        ];
        let note = crate::model::EventKind::RunNote {
            message: format!(
                "the framework reported 2 tests but prova saw 1 individually (condensed or quiet output): {}, so flaky detection and durations are incomplete.",
                crate::model::PASSES_NOT_RECORDED
            ),
        };
        let s = store_in_envs(&runs, |_| 5, vec![(1, note)]);
        let id = crate::store::test_id("s", &k);
        let st = stats(&s, &id, 20).unwrap().unwrap();
        assert_eq!(st.passes_unseen, 1);
        let c = failure_context(&s, &id, "r1").unwrap().unwrap();
        assert!(c.passes_unseen);
    }

    /// Release-candidate acceptance: one failure and two passes, the failure
    /// by chance with HANG=1, was called environment-dependent.
    #[test]
    fn environment_dependent_needs_two_results_on_each_side() {
        let k = TestKey::new(vec![], "TestClock");
        let run = |env: serde_json::Value, o: Outcome| ("tree:a", env, vec![(k.clone(), o)]);
        let hang = serde_json::json!({"__fingerprint": {"HANG": "h1"}});
        let none = serde_json::json!({});
        let id = crate::store::test_id("s", &k);
        let thin = store_in_envs(
            &[
                run(hang.clone(), Outcome::Failed),
                run(none.clone(), Outcome::Passed),
                run(none.clone(), Outcome::Passed),
            ],
            |_| 5,
            Vec::new(),
        );
        let st = stats(&thin, &id, 20).unwrap().unwrap();
        assert!(st.env_dependent.is_empty(), "{:?}", st.env_dependent);
        let enough = store_in_envs(
            &[
                run(hang.clone(), Outcome::Failed),
                run(hang, Outcome::Failed),
                run(none.clone(), Outcome::Passed),
                run(none, Outcome::Passed),
            ],
            |_| 5,
            Vec::new(),
        );
        let st = stats(&enough, &id, 20).unwrap().unwrap();
        assert_eq!(st.env_dependent, ["HANG"]);
    }

    /// A variable unique to each run (an attempt counter) differs between
    /// every pass and failure, so it explains nothing: the test stays flaky
    /// (review of PR 128). A setting repeats its value on at least one side.
    #[test]
    fn a_per_run_variable_does_not_make_a_flaky_test_environment_dependent() {
        let k = TestKey::new(vec![], "TestClock");
        let id = crate::store::test_id("s", &k);
        let attempt = |n: &str, o: Outcome| {
            let env = serde_json::json!({"__fingerprint": {"ATTEMPT": n}});
            ("tree:a", env, vec![(k.clone(), o)])
        };
        let s = store_in_envs(
            &[
                attempt("1", Outcome::Passed),
                attempt("2", Outcome::Failed),
                attempt("3", Outcome::Passed),
                attempt("4", Outcome::Failed),
            ],
            |_| 5,
            Vec::new(),
        );
        let st = stats(&s, &id, 20).unwrap().unwrap();
        assert!(st.env_dependent.is_empty(), "{:?}", st.env_dependent);
    }

    /// Issue 91: the slow budget read the whole `stats` of each test as it
    /// started; the lean query must give the same p95 (and none for zeros).
    #[test]
    fn the_slow_budget_p95_matches_the_stats_p95() {
        let k = TestKey::new(vec!["example.com/calc".into()], "TestTiming");
        let runs: Vec<_> = (0..8)
            .map(|_| ("tree:a", vec![(k.clone(), Outcome::Passed)]))
            .collect();
        let s = store_with_ms(&runs, |i| 100 * (i as u64 + 1));
        let id = crate::store::test_id("s", &k);
        let full = stats(&s, &id, 20).unwrap().unwrap().p95_ms;
        assert_eq!(full, Some(800));
        assert_eq!(usual_p95_ms(&s, &id).unwrap(), full);
        // The same name in another suite is no history of this one (ADR 0037).
        let other = crate::store::test_id("other", &k);
        assert_eq!(usual_p95_ms(&s, &other).unwrap(), None);
        // Zero durations are a framework that reports no time.
        let z = store_with_ms(&runs, |_| 0);
        assert_eq!(usual_p95_ms(&z, &id).unwrap(), None);
    }

    /// Review of PR 126 (C): the runs cut short while a test ran were found by
    /// name and suite alone: another binary's test of the same name was
    /// blamed for them.
    #[test]
    fn cut_short_runs_are_of_the_same_test_and_place() {
        let key = |file: &str| TestKey {
            file: Some(file.to_owned()),
            path: vec!["tests".into()],
            name: "x".into(),
        };
        let (a, b) = (key("calc"), key("geo"));
        let s = store_with(&[(
            "tree:a",
            vec![(a.clone(), Outcome::Errored), (b.clone(), Outcome::Passed)],
        )]);
        let of = |k: &TestKey| cut_short_runs(&s, &crate::store::test_id("s", k)).unwrap();
        assert_eq!(of(&a).len(), 1);
        assert!(of(&b).is_empty(), "another binary's test of the same name");
    }

    /// Round 17: `prova flaky` listed a Go test twice, once under the bare
    /// name the text output gave and once under its package.
    #[test]
    fn a_test_recorded_bare_and_qualified_is_one_flaky_row() {
        let bare = TestKey::new(vec![], "TestFlakyClock");
        let full = TestKey::new(vec!["example.com/calc".into()], "TestFlakyClock");
        let s = store_with(&[
            ("tree:a", vec![(bare.clone(), Outcome::Failed)]),
            ("tree:a", vec![(bare, Outcome::Passed)]),
            ("tree:a", vec![(full.clone(), Outcome::Failed)]),
            ("tree:a", vec![(full, Outcome::Passed)]),
        ]);
        let f = flaky(&s, None, 50).unwrap();
        assert_eq!(
            f.len(),
            1,
            "{:?}",
            f.iter().map(|t| &t.display).collect::<Vec<_>>()
        );
        assert_eq!(f[0].display, "example.com/calc::TestFlakyClock");
        assert_eq!(f[0].aliases, ["TestFlakyClock"]);
    }

    /// Review of PR 115 (C): a test superseded in one run is still a
    /// candidate for `flaky` through its other runs' own failures.
    #[test]
    fn a_test_superseded_in_one_run_is_still_flaky_through_its_other_runs() {
        let bare = TestKey::new(vec![], "tests::x");
        let full = TestKey::new(vec!["calc".into()], "tests::x");
        let s = store_with(&[
            (
                "tree:a",
                vec![
                    (bare.clone(), Outcome::Failed),
                    (full.clone(), Outcome::Failed),
                ],
            ),
            ("tree:a", vec![(bare.clone(), Outcome::Failed)]),
            ("tree:a", vec![(bare.clone(), Outcome::Passed)]),
            ("tree:a", vec![(bare.clone(), Outcome::Failed)]),
        ]);
        s.conn()
            .execute(
                "INSERT INTO superseded (run_id, test_id, by_id) VALUES ('r0', ?1, ?2)",
                params![
                    crate::store::test_id("s", &bare),
                    crate::store::test_id("s", &full)
                ],
            )
            .unwrap();
        let ids = flaky_candidates(&s, None, None).unwrap();
        assert!(
            ids.contains(&crate::store::test_id("s", &bare)),
            "the bare name failed unsuperseded in runs 1 and 3: {ids:?}"
        );
    }

    #[test]
    fn flaky_candidates_read_failures_by_index_not_every_attempt() {
        let s = store_with(&[]);
        let mut stmt = s
            .conn()
            .prepare(&format!("EXPLAIN QUERY PLAN {FLAKY_CANDIDATES_IN_SUITE}"))
            .unwrap();
        let plan: Vec<String> = stmt
            .query_map(params![Some("s"), Some("r0")], |r| r.get(3))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        // The suite's tests, then their failures by index: a scan of
        // attempts (even of failing ones, of every suite) grows with all
        // history.
        assert!(
            plan.iter().any(|l| l.contains("attempts_failing"))
                && !plan.iter().any(|l| l.starts_with("SCAN")),
            "{plan:?}"
        );
    }

    /// The VM steps SQLite takes to run `sql` to the end: work done, which
    /// a query plan does not show (an index search can still read a whole
    /// history). Binds as many of `args` as the statement takes.
    fn vm_steps(s: &Store, sql: &str, args: &[&dyn rusqlite::ToSql]) -> i32 {
        let mut st = s.conn().prepare(sql).unwrap();
        for (i, arg) in args.iter().enumerate().take(st.parameter_count()) {
            st.raw_bind_parameter(i + 1, *arg).unwrap();
        }
        {
            let mut rows = st.raw_query();
            while rows.next().unwrap().is_some() {}
        }
        st.get_status(rusqlite::StatementStatus::VmStep)
    }

    /// The VM steps SQLite takes to give `newest_by_creation` the rows it
    /// reads of `sql`, for the `k` latest runs: a sort of the whole history
    /// before the first row would show here.
    fn walk_steps(s: &Store, sql: &str, args: &[&dyn rusqlite::ToSql], k: usize) -> i32 {
        let mut st = s.conn().prepare(sql).unwrap();
        newest_by_creation::<rusqlite::types::Value>(st.query(args).unwrap(), k).unwrap();
        st.get_status(rusqlite::StatementStatus::VmStep)
    }

    /// A store where one test passed in `n` earlier runs (of code `code(i)`)
    /// and then once more, in run `r{n}` of code `tree:now`.
    fn history_of(n: usize, code: impl Fn(usize) -> String) -> Store {
        let key = TestKey::new(vec![], "t");
        let codes: Vec<String> = (0..n).map(code).chain(["tree:now".to_owned()]).collect();
        let runs: Vec<_> = codes
            .iter()
            .map(|c| (c.as_str(), vec![(key.clone(), Outcome::Passed)]))
            .collect();
        store_with(&runs)
    }

    /// Recording a run reads, per passing test, whether its history makes
    /// the result impossible: that must not read the whole history (a run
    /// of 1000 tests with 2000 earlier runs each took 45 s).
    #[test]
    fn checking_a_pass_against_history_does_not_read_all_of_it() {
        let steps = |s: &Store, n: usize| {
            let sql = passes_with_history(same_code_passes(s, "tree:now", "s").unwrap());
            vm_steps(s, &sql, &[&format!("r{n}"), &1000i64, &"tree:now", &"s"])
        };
        // A test with a long history, with the same or other code.
        for code in [(|_| "tree:now".to_owned()) as fn(usize) -> String, |i| {
            format!("tree:{i}")
        }] {
            let (few, many) = (
                steps(&history_of(40, code), 40),
                steps(&history_of(400, code), 400),
            );
            assert!(many < few * 2, "40 runs: {few} steps, 400 runs: {many}");
        }
        // A test new to a code with many runs (outside git, every run).
        let new_test = |n: usize| {
            let (t, u) = (TestKey::new(vec![], "t"), TestKey::new(vec![], "u"));
            let runs: Vec<_> = (0..=n)
                .map(|i| {
                    (
                        "tree:now",
                        vec![(if i == n { &t } else { &u }.clone(), Outcome::Passed)],
                    )
                })
                .collect();
            steps(&store_with(&runs), n)
        };
        let (few, many) = (new_test(40), new_test(400));
        assert!(many < few * 2, "40 runs: {few} steps, 400 runs: {many}");
        // A test with a long history of other code, on a code that ran many
        // times in other suites (their runs cannot hold this suite's test).
        let busy_elsewhere = |n: usize| {
            let s = history_of(n, |i| format!("tree:{i}"));
            let v = serde_json::json!({});
            for i in 0..=FEW_RUNS_OF_A_CODE {
                let id = format!("o{i}");
                s.create_run(&crate::store::NewRun {
                    id: &id,
                    suite: "other",
                    spec: &v,
                    cwd: "/",
                    code: "tree:now",
                    env: &v,
                    machine: &v,
                    origin: &v,
                    created_ms: 1,
                })
                .unwrap();
            }
            steps(&s, n)
        };
        let (few, many) = (busy_elsewhere(40), busy_elsewhere(400));
        assert!(many < few * 2, "40 runs: {few} steps, 400 runs: {many}");
    }

    /// Round 9: results printed at once, by a test known to take longer.
    #[test]
    fn a_pass_faster_than_its_test_ever_passed_with_the_same_code_is_implausible() {
        let key = TestKey::new(vec![], "t");
        let check = |codes: &[&str], ms: &[u64]| {
            let runs: Vec<_> = codes
                .iter()
                .map(|c| (*c, vec![(key.clone(), Outcome::Passed)]))
                .collect();
            let s = store_with_ms(&runs, |i| ms[i]);
            implausible_pass(&s, &format!("r{}", codes.len() - 1), 1000).unwrap()
        };
        let history = |fastest_ms| {
            Some(Implausible::History {
                display: "t".into(),
                fastest_ms,
            })
        };
        assert_eq!(check(&["c", "c", "c"], &[4000, 3000, 1]), history(3000));
        assert_eq!(
            check(&["c", "c", "c"], &[4000, 3000, 2000]),
            Some(Implausible::Own {
                display: "t".into(),
                ms: 2000
            })
        );
        // Once fast enough, or passed once only, or with other code: plausible.
        assert_eq!(check(&["c", "c", "c"], &[4000, 900, 1]), None);
        assert_eq!(check(&["c", "c"], &[4000, 1]), None);
        assert_eq!(check(&["c", "x", "c"], &[4000, 3000, 1]), None);
        // Many runs of one code: read by test, the same answer.
        let codes = ["c"; 203];
        let mut ms = [4000; 203];
        ms[202] = 1;
        assert_eq!(check(&codes, &ms), history(4000));
    }

    #[test]
    fn a_tests_recent_runs_are_read_without_all_of_its_history() {
        let id = crate::store::test_id("s", &TestKey::new(vec![], "t"));
        // In every run: about the limit is read, however long the history.
        let read = |n: usize| {
            let s = history_of(n, |_| "tree:now".to_owned());
            latest_counted_runs(&s, std::slice::from_ref(&id), 10, None)
                .unwrap()
                .1
        };
        assert!(read(400) <= 11, "{}", read(400));
        // In few of the suite's runs (a test since removed, or rarely
        // selected): only its own results are read, not the suite's runs.
        let sparse = |n: usize| {
            let (t, other) = (TestKey::new(vec![], "t"), TestKey::new(vec![], "u"));
            let runs: Vec<_> = (0..n)
                .map(|i| {
                    (
                        "c",
                        vec![(if i < 3 { &t } else { &other }.clone(), Outcome::Passed)],
                    )
                })
                .collect();
            let s = store_with(&runs);
            latest_counted_runs(&s, std::slice::from_ref(&id), 10, None)
                .unwrap()
                .1
        };
        assert_eq!(sparse(400), 3);
    }

    /// Runs overlap: a result of an older run can be recorded after a newer
    /// run started. The runs are still the latest by creation.
    #[test]
    fn the_latest_counted_runs_follow_creation_when_runs_overlap() {
        let u = TestKey::new(vec![], "u");
        let s = store_with(&[
            ("c", vec![(u.clone(), Outcome::Passed)]),
            ("c", vec![(u.clone(), Outcome::Passed)]),
            ("c", vec![(u, Outcome::Passed)]),
        ]);
        // r0, r1, r2 were created at 10, 20, 30; r0 recorded t last.
        s.conn()
            .execute(
                "INSERT INTO tests (id, suite, path, name, display, first_seen_ms)
                 VALUES ('t', 's', '[]', 't', 't', 1)",
                [],
            )
            .unwrap();
        for (run, ts) in [("r0", 500), ("r1", 25), ("r2", 35)] {
            s.conn()
                .execute(
                    "INSERT INTO attempts (run_id, test_id, attempt, outcome, source, ts_ms)
                     VALUES (?1, 't', 1, 'passed', 2, ?2)",
                    params![run, ts],
                )
                .unwrap();
        }
        let (runs, _) = latest_counted_runs(&s, &["t".to_owned()], 2, None).unwrap();
        assert_eq!(runs, ["r2", "r1"]);
    }

    /// The clock stepped back between the creation of the current run and
    /// its result: the run is still its own latest.
    #[test]
    fn the_current_run_counts_when_the_clock_stepped_back() {
        let u = TestKey::new(vec![], "u");
        let s = store_with(&[
            ("c", vec![(u.clone(), Outcome::Passed)]),
            ("c", vec![(u.clone(), Outcome::Passed)]),
            ("c", vec![(u, Outcome::Passed)]),
        ]);
        s.conn()
            .execute(
                "INSERT INTO tests (id, suite, path, name, display, first_seen_ms)
                 VALUES ('t', 's', '[]', 't', 't', 1)",
                [],
            )
            .unwrap();
        // r0, r1, r2 were created at 10, 20, 30; r2 recorded t at 5.
        for (run, ts) in [("r0", 12), ("r1", 22), ("r2", 5)] {
            s.conn()
                .execute(
                    "INSERT INTO attempts (run_id, test_id, attempt, outcome, source, ts_ms)
                     VALUES (?1, 't', 1, 'passed', 2, ?2)",
                    params![run, ts],
                )
                .unwrap();
        }
        let (runs, _) = latest_counted_runs(&s, &["t".to_owned()], 1, Some("r2")).unwrap();
        assert_eq!(runs, ["r2"]);
    }

    /// A store with runs r0..r{n-1} of test `u` (created at 10, 20, ...)
    /// and test `t`, whose results are (run, outcome, duration, recorded at).
    fn overlapping(n: usize, t: &[(&str, &str, i64, i64)]) -> Store {
        let u = TestKey::new(vec![], "u");
        let runs: Vec<_> = (0..n)
            .map(|_| ("c", vec![(u.clone(), Outcome::Passed)]))
            .collect();
        let s = store_with(&runs);
        s.conn()
            .execute(
                "INSERT INTO tests (id, suite, path, name, display, first_seen_ms)
                 VALUES ('t', 's', '[]', 't', 't', 1)",
                [],
            )
            .unwrap();
        for (run, outcome, ms, ts) in t {
            s.conn()
                .execute(
                    "INSERT INTO attempts (run_id, test_id, attempt, outcome, source, duration_ms, ts_ms)
                     VALUES (?1, 't', 1, ?2, 2, ?3, ?4)",
                    params![run, outcome, ms, ts],
                )
                .unwrap();
        }
        s
    }

    /// The clock stepped back during run r1 (created after r0), so r1 put
    /// its pass of t at a time before r0 even started. r1 is still the
    /// last time: a result is never older than its run (review of #132:
    /// the walk stopped at r0's skip, and a false pass verified).
    #[test]
    fn a_result_recorded_after_the_clock_stepped_back_keeps_its_run_order() {
        use crate::model::{EVENT_VERSION, Event, EventKind, Status};
        let d = std::env::temp_dir().join(format!(
            "prova-analysis-{}-{}",
            std::process::id(),
            crate::ids::new_run_id()
        ));
        std::fs::create_dir_all(&d).unwrap();
        let s = Store::open_dir(&d, &d.join(".prova")).unwrap();
        let v = serde_json::json!({});
        let t = TestKey::new(vec![], "t");
        // (run, created, outcome of t, recorded at)
        for (id, created, outcome, ts) in [
            ("q", 100, Outcome::Skipped, 130),
            ("r", 200, Outcome::Passed, 90),
        ] {
            s.create_run(&crate::store::NewRun {
                id,
                suite: "s",
                spec: &v,
                cwd: "/",
                code: "c",
                env: &v,
                machine: &v,
                origin: &v,
                created_ms: created,
            })
            .unwrap();
            s.mark_started(id, 1, created + 1).unwrap();
            s.append_events(&[Event {
                v: EVENT_VERSION,
                run: id.to_owned(),
                seq: 1,
                ts_ms: ts,
                kind: EventKind::TestFinished {
                    test: t.clone(),
                    attempt: 1,
                    outcome,
                    duration_ms: Some(5),
                    message: None,
                    source: crate::model::Level::Recognized,
                    subtest: false,
                    passed_in_iteration: false,
                },
            }])
            .unwrap();
            s.finish_run(
                id,
                100,
                created + 50,
                Status::Finished,
                Some(Outcome::Passed),
                Some(0),
                None,
                vec![],
                None,
            )
            .unwrap();
        }
        let id = crate::store::test_id("s", &t);
        let stored: i64 = s
            .conn()
            .query_row("SELECT ts_ms FROM attempts WHERE run_id = 'r'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(stored, 200);
        assert!(!skipped_last_time(&s, &id, "now"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A small xorshift generator: random histories, the same each run.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    /// 0.3.3's queries (d9760e7), the oracle of `newest_by_creation`: they
    /// sorted the whole history by run creation.
    const OLD_USUAL_CREATED: &str = "SELECT r.created_ms FROM attempts a JOIN runs r ON r.id = a.run_id
              WHERE a.test_id = ?1 AND a.outcome = 'passed' AND a.duration_ms IS NOT NULL
                AND r.status = 'finished'
                AND r.id NOT IN (SELECT run_id FROM forgotten)
                AND NOT EXISTS (SELECT 1 FROM events w WHERE w.run_id = r.id AND w.kind = 'run_warning'
                                AND w.payload LIKE '%; no evidence about the tests%')
                AND NOT EXISTS (SELECT 1 FROM superseded s WHERE s.run_id = a.run_id AND s.test_id = a.test_id)
              ORDER BY r.created_ms DESC LIMIT 20";
    const OLD_SKIP: &str = "SELECT a.outcome = 'skipped', r.created_ms, r.id FROM attempts a JOIN runs r ON r.id = a.run_id
                          WHERE a.test_id = ?1 AND a.run_id <> ?2 AND r.status = 'finished'
                          ORDER BY r.created_ms DESC LIMIT 1";

    /// Random overlapping history of test `t`: returns the store and number of runs.
    fn random_history(rng: &mut Rng, ties: bool) -> (Store, usize) {
        let n = 2 + rng.below(40) as usize;
        let s = store_with(&[]);
        s.conn().execute("INSERT INTO tests (id, suite, path, name, display, first_seen_ms) VALUES ('t', 's', '[]', 't', 't', 1)", []).unwrap();
        let v = serde_json::json!({});
        let mut created = Vec::new();
        for i in 0..n {
            let c = if ties {
                10 * (1 + rng.below(8) as i64)
            } else {
                10 * (i as i64 + 1) + rng.below(7) as i64
            };
            created.push(c);
            let id = format!("r{i}");
            s.create_run(&crate::store::NewRun {
                id: &id,
                suite: "s",
                spec: &v,
                cwd: "/",
                code: "c",
                env: &v,
                machine: &v,
                origin: &v,
                created_ms: c as u64,
            })
            .unwrap();
            s.mark_started(&id, 1, c as u64 + 1).unwrap();
            let status = if rng.below(8) == 0 {
                crate::model::Status::Cancelled
            } else {
                crate::model::Status::Finished
            };
            s.finish_run(
                &id,
                100,
                c as u64 + 5,
                status,
                Some(Outcome::Passed),
                Some(0),
                None,
                vec![],
                None,
            )
            .unwrap();
        }
        for (i, c) in created.iter().enumerate() {
            let attempts = rng.below(4);
            for at in 1..=attempts {
                let outcome = ["passed", "passed", "skipped", "failed"][rng.below(4) as usize];
                let ms = 1 + rng.below(1000) as i64;
                let wide = if rng.below(3) == 0 { 600 } else { 30 };
                let ts = c + if rng.below(4) == 0 {
                    0
                } else {
                    rng.below(wide) as i64
                };
                s.conn()
                    .execute(
                        "INSERT INTO attempts (run_id, test_id, attempt, outcome, source, duration_ms, ts_ms)
                         VALUES (?1, 't', ?2, ?3, 2, ?4, ?5)",
                        params![format!("r{i}"), at as i64, outcome, ms, ts],
                    )
                    .unwrap();
            }
        }
        (s, n)
    }

    fn new_created(s: &Store, sql: &str, args: &[&dyn rusqlite::ToSql], k: usize) -> Vec<i64> {
        // Column 3 replaced by the run's creation, to compare as multisets.
        let sql = sql
            .replacen("a.duration_ms\n", "r.created_ms\n", 1)
            .replacen("a.outcome = 'skipped'\n", "r.created_ms\n", 1);
        let mut st = s.conn().prepare(&sql).unwrap();
        let (mut v, _) = newest_by_creation::<i64>(st.query(args).unwrap(), k).unwrap();
        v.sort_unstable();
        v
    }

    fn check(histories: usize) -> (usize, usize, String) {
        let mut rng = Rng(0x9e3779b97f4a7c15);
        let (mut trials, mut bad, mut first) = (0, 0, String::new());
        for trial in 0..histories {
            let ties = trial % 2 == 0;
            let (s, n) = random_history(&mut rng, ties);
            trials += 1;
            // usual
            let mut want: Vec<i64> = s
                .conn()
                .prepare(OLD_USUAL_CREATED)
                .unwrap()
                .query_map(params!["t"], |r| r.get(0))
                .unwrap()
                .map(|r| r.unwrap())
                .collect();
            want.sort_unstable();
            let got = new_created(&s, USUAL_PASSES, &[&"t"], 20);
            if got != want {
                bad += 1;
                if first.is_empty() {
                    first = format!("usual trial {trial}: got {got:?} want {want:?}");
                }
            }
            // skipped, as of every run
            for cur in 0..n {
                let cur = format!("r{cur}");
                let old: Option<(bool, i64, String)> = s
                    .conn()
                    .query_row(OLD_SKIP, params!["t", cur], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                    })
                    .optional()
                    .unwrap();
                let got = new_created(&s, SKIPPED_LAST_TIME, &[&"t", &cur], 1);
                let want: Vec<i64> = old.iter().map(|o| o.1).collect();
                if got != want {
                    bad += 1;
                    if first.is_empty() {
                        first = format!("skip trial {trial} cur {cur}: got {got:?} want {want:?}");
                    }
                    continue;
                }
                // Value check when the newest creation is held by one run whose results agree.
                if let Some((_, c, _)) = &old {
                    let vals: Vec<bool> = s.conn().prepare("SELECT a.outcome = 'skipped' FROM attempts a JOIN runs r ON r.id = a.run_id WHERE a.test_id = 't' AND a.run_id <> ?1 AND r.status = 'finished' AND r.created_ms = ?2").unwrap()
                        .query_map(params![cur, c], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
                    if vals.iter().all(|v| *v == vals[0]) {
                        let got = skipped_last_time(&s, "t", &cur);
                        if got != vals[0] {
                            bad += 1;
                            if first.is_empty() {
                                first = format!(
                                    "skip value trial {trial} cur {cur}: got {got} want {}",
                                    vals[0]
                                );
                            }
                        }
                    }
                }
            }
        }
        (trials, bad, first)
    }

    /// The rows the walk keeps are those 0.3.3's whole-history queries gave
    /// (up to the order of runs created in the same millisecond), on random
    /// overlapping histories: equal creation times, cancelled runs, several
    /// results per run, results recorded late or as their run was created.
    #[test]
    fn the_newest_by_creation_are_those_the_whole_history_gives() {
        let (trials, bad, first) = check(50);
        assert_eq!(bad, 0, "{trials} histories: {first}");
    }

    /// Runs overlap: the slow passes of two runs that started first were
    /// recorded after 20 later runs. The usual time is that of the 20
    /// latest runs (RC probe of 0.3.4: no SLOW event, budget from r0, r1).
    #[test]
    fn the_usual_time_comes_from_the_latest_runs_when_runs_overlap() {
        let names: Vec<String> = (0..22).map(|i| format!("r{i}")).collect();
        let t: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let (ms, ts) = if i < 2 {
                    (1000, 10_000)
                } else {
                    (20, 10 * (i as i64 + 1) + 5)
                };
                (r.as_str(), "passed", ms, ts)
            })
            .collect();
        let s = overlapping(22, &t);
        assert_eq!(usual_p95_ms(&s, "t").unwrap(), Some(20));
    }

    /// Runs overlap: r0 skipped t but recorded it after r1, created later,
    /// passed it. Last time is r1 (RC probe of 0.3.4: the "passed before
    /// were skipped now" warning was missing, and the pass verified).
    #[test]
    fn skipped_last_time_follows_creation_when_runs_overlap() {
        let s = overlapping(3, &[("r0", "skipped", 0, 500), ("r1", "passed", 5, 25)]);
        assert!(!skipped_last_time(&s, "t", "r2"));
        let s = overlapping(3, &[("r0", "passed", 5, 500), ("r1", "skipped", 0, 25)]);
        assert!(skipped_last_time(&s, "t", "r2"));
    }

    /// Reading a test's results newest first follows the index: a sort
    /// would read all of them before the first.
    #[test]
    fn results_are_read_newest_first_without_a_sort() {
        let s = store_with(&[]);
        let plan: Vec<String> = s
            .conn()
            .prepare(&format!("EXPLAIN QUERY PLAN {RESULTS_NEWEST_FIRST}"))
            .unwrap()
            .query_map(params!["t", None::<String>], |r| r.get(3))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(!plan.iter().any(|l| l.contains("TEMP B-TREE")), "{plan:?}");
    }

    /// Every run ends by asking this of each test it skipped.
    #[test]
    fn whether_a_test_was_skipped_last_time_reads_its_last_result_only() {
        let steps = |n: usize| {
            let s = history_of(n, |_| "tree:now".to_owned());
            let id = crate::store::test_id("s", &TestKey::new(vec![], "t"));
            walk_steps(&s, SKIPPED_LAST_TIME, &[&id, &format!("r{n}")], 1)
        };
        let (few, many) = (steps(40), steps(400));
        assert!(many < few * 2, "40 runs: {few} steps, 400 runs: {many}");
    }

    /// The runs that count, as the whole history read in one query found
    /// them before (the oracle), for every limit and as of every run.
    #[test]
    fn the_latest_counted_runs_are_those_the_whole_history_gives() {
        const ORACLE: &str = "SELECT r.id FROM runs r WHERE r.id IN (
              SELECT a3.run_id FROM attempts a3 JOIN runs r3 ON r3.id = a3.run_id
              WHERE a3.test_id = ?1
                AND (r3.status = 'finished' OR r3.id = ?3 OR a3.outcome <> 'errored')
                AND (r3.id = ?3 OR NOT EXISTS (SELECT 1 FROM events w WHERE w.run_id = r3.id
                     AND w.kind = 'run_warning' AND w.payload LIKE '%; no evidence about the tests%'))
                AND r3.id NOT IN (SELECT run_id FROM forgotten)
                AND (?3 IS NULL OR r3.created_ms <= (SELECT created_ms FROM runs WHERE id = ?3)))
            ORDER BY r.created_ms DESC LIMIT ?2";
        let (t, u) = (TestKey::new(vec![], "t"), TestKey::new(vec![], "u"));
        let pattern = [
            Outcome::Passed,
            Outcome::Failed,
            Outcome::Errored,
            Outcome::Passed,
            Outcome::Skipped,
        ];
        let runs: Vec<EnvRun<'_>> = (0..24)
            .map(|i| {
                let results = if i % 7 == 3 {
                    vec![(u.clone(), Outcome::Passed)]
                } else {
                    vec![(t.clone(), pattern[i % pattern.len()])]
                };
                ("c", serde_json::json!({}), results)
            })
            .collect();
        let no_evidence = crate::model::EventKind::RunWarning {
            message: "printed at once; no evidence about the tests".into(),
        };
        let s = store_in_envs(
            &runs,
            |_| 5,
            vec![(5, no_evidence.clone()), (17, no_evidence)],
        );
        s.conn()
            .execute(
                "INSERT INTO forgotten (run_id, reason, created_ms) VALUES ('r9', 'x', 1)",
                [],
            )
            .unwrap();
        let id = crate::store::test_id("s", &t);
        let as_of: Vec<Option<String>> = std::iter::once(None)
            .chain((0..24).map(|i| Some(format!("r{i}"))))
            .collect();
        for current in &as_of {
            for limit in 0..26usize {
                let want: Vec<String> = s
                    .conn()
                    .prepare(ORACLE)
                    .unwrap()
                    .query_map(params![id, limit as i64, current], |r| r.get(0))
                    .unwrap()
                    .map(|r| r.unwrap())
                    .collect();
                let (got, _) =
                    latest_counted_runs(&s, std::slice::from_ref(&id), limit, current.as_deref())
                        .unwrap();
                assert_eq!(got, want, "limit {limit}, as of {current:?}");
            }
        }
    }

    #[test]
    fn quiet_runs_are_looked_for_among_the_counted_runs_only() {
        let steps = |n: usize| {
            let s = history_of(n, |_| "tree:now".to_owned());
            let id = crate::store::test_id("s", &TestKey::new(vec![], "t"));
            let counted =
                serde_json::to_string(&(n - 9..=n).map(|i| format!("r{i}")).collect::<Vec<_>>())
                    .unwrap();
            vm_steps(
                &s,
                QUIET_RUNS,
                &[&id, &crate::model::PASSES_NOT_RECORDED, &counted],
            )
        };
        let (few, many) = (steps(40), steps(400));
        assert!(many < few * 2, "40 runs: {few} steps, 400 runs: {many}");
    }

    #[test]
    fn a_tests_usual_time_reads_its_recent_passes_only() {
        // Also a Go name seen before its package (`(package pending) #N`),
        // superseded in every run: none of its results count.
        for pending in [false, true] {
            let steps = |n: usize| {
                let mut key = TestKey::new(vec![], "t");
                if pending {
                    key.file = Some("(package pending) #1".into());
                }
                let runs: Vec<_> = (0..n)
                    .map(|_| ("tree:now", vec![(key.clone(), Outcome::Passed)]))
                    .collect();
                let s = store_with(&runs);
                let id = crate::store::test_id("s", &key);
                if pending {
                    s.conn()
                        .execute(
                            "INSERT INTO superseded (run_id, test_id, by_id)
                             SELECT run_id, test_id, test_id FROM attempts",
                            [],
                        )
                        .unwrap();
                }
                walk_steps(&s, USUAL_PASSES, &[&id], 20)
            };
            let (few, many) = (steps(40), steps(400));
            assert!(
                many < few * 2,
                "pending {pending}: 40 runs: {few} steps, 400 runs: {many}"
            );
        }
    }

    #[test]
    fn nearest_rank_percentiles() {
        let v = [10, 20, 30, 40, 50, 60, 70, 80, 90, 100];
        assert_eq!(percentile(&v, 50.0), Some(50));
        assert_eq!(percentile(&v, 95.0), Some(100));
        assert_eq!(percentile(&[7], 95.0), Some(7));
        assert_eq!(percentile(&[], 50.0), None);
    }
}

/// One test's typical duration over its recent results (ADR 0027 §7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SlowRow {
    pub test: String,
    pub suite: String,
    /// Results with a duration the numbers come from.
    pub runs: usize,
    pub p50_ms: u64,
    pub p95_ms: u64,
}

/// The `n` slowest tests, worst first by p50 then p95, over each test's
/// last `window` finished results with a duration. Like history, a test is
/// one row per suite (ADR 0037). Forgotten runs and runs that are no
/// evidence about the tests do not count (as in `test_runs`).
pub fn slowest(
    store: &Store,
    suite: Option<&str>,
    n: usize,
    window: usize,
) -> Result<Vec<SlowRow>> {
    let mut stmt = store.conn().prepare(
        "SELECT t.display, t.suite, a.duration_ms, t.file FROM (
             SELECT a.test_id, a.duration_ms,
                    row_number() OVER (PARTITION BY a.test_id ORDER BY a.ts_ms DESC) AS rn
               FROM attempts a JOIN runs r ON r.id = a.run_id
              WHERE a.duration_ms IS NOT NULL AND a.outcome IN ('passed', 'failed')
                AND r.status = 'finished'
                AND NOT EXISTS (SELECT 1 FROM superseded s WHERE s.run_id = a.run_id AND s.test_id = a.test_id)
                AND r.id NOT IN (SELECT run_id FROM forgotten)
                AND NOT EXISTS (SELECT 1 FROM events w WHERE w.run_id = r.id AND w.kind = 'run_warning'
                                  AND w.payload LIKE '%; no evidence about the tests%')
         ) a JOIN tests t ON t.id = a.test_id
         WHERE a.rn <= ?1 AND (?2 IS NULL OR t.suite = ?2)",
    )?;
    let rows = stmt.query_map(params![window as i64, suite], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)? as u64,
            r.get::<_, Option<String>>(3)?,
        ))
    })?;
    let names = Names::new(store);
    let mut by_test: BTreeMap<(String, String), Vec<u64>> = BTreeMap::new();
    for row in rows {
        let (display, suite, ms, file) = row?;
        by_test
            .entry((names.name(&display, file.as_deref()), suite))
            .or_default()
            .push(ms);
    }
    let mut out: Vec<SlowRow> = by_test
        .into_iter()
        .filter_map(|((test, suite), mut ms)| {
            ms.sort_unstable();
            Some(SlowRow {
                test,
                suite,
                runs: ms.len(),
                p50_ms: percentile(&ms, 50.0)?,
                p95_ms: percentile(&ms, 95.0)?,
            })
        })
        .collect();
    out.sort_by(|a, b| {
        b.p50_ms
            .cmp(&a.p50_ms)
            .then(b.p95_ms.cmp(&a.p95_ms))
            .then(a.test.cmp(&b.test))
    });
    out.truncate(n);
    Ok(out)
}
