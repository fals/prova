//! Medium tests for ADR 0040 section 2: a run blocked on a file lock held by
//! a process that is not its own is waiting, not stalled. Medium because the
//! evidence is the kernel's `/proc/locks` and real `flock(1)` processes; a
//! smaller test cannot see a waiter, a holder and a supervisor together.
//! Linux only: elsewhere there is no `/proc/locks`, and a lock wait is a stall.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

const PROVA: &str = env!("CARGO_BIN_EXE_prova");

fn workspace(name: &str, toml: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("prova-lw-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("prova.toml"), toml).unwrap();
    d
}

fn prova(dir: &Path, args: &[&str]) -> Output {
    Command::new(PROVA)
        .args(args)
        .current_dir(dir)
        .env("PROVA_HOME", format!("{}.home", dir.display()))
        .output()
        .expect("run prova")
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        panic!(
            "{e}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    })
}

/// A process outside any run that holds a lock. Its whole group is killed
/// when it is dropped, so a failed test leaves nothing holding the lock.
struct Holder(Child);

impl Holder {
    fn pid(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{}", self.0.id())])
            .status();
        let _ = self.0.wait();
    }
}

/// Holds `lock` for `secs` seconds. Returns once it holds the lock (it says
/// so), so nothing waits on a guess.
fn hold_for(lock: &Path, secs: u32) -> Holder {
    use std::os::unix::process::CommandExt;
    let mut holder = Command::new("flock")
        .args(["-x"])
        .arg(lock)
        .args(["sh", "-c", &format!("echo held; exec sleep {secs}")])
        .stdout(Stdio::piped())
        .process_group(0)
        .spawn()
        .expect("flock(1) is needed for these tests");
    let mut line = String::new();
    BufReader::new(holder.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line.trim(), "held");
    Holder(holder)
}

fn hold(lock: &Path) -> Holder {
    hold_for(lock, 120)
}

fn suite(extra: &str) -> String {
    format!("[suite.locked]\nrun = \"flock -x lock echo got-it\"\nstall_after = \"2s\"\n{extra}\n")
}

fn wait(dir: &Path, id: &str, until: &str, max: &str) -> Output {
    prova(
        dir,
        &["wait", id, "--until", until, "--max-wait", max, "--json"],
    )
}

/// Polls short waits until the run reports `waiting`, at most 20 s. Returns
/// that snapshot. A bounded wait on the event, not a guess at how long the
/// supervisor takes.
fn wait_until_waiting(dir: &Path, id: &str) -> serde_json::Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let s = json(&wait(dir, id, "stall", "1s"));
        if !s["waiting"].is_null() {
            return s;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no `waiting` within 20 s: {s}"
        );
    }
}

/// A batch run's output once the locked suite shows as `WAITING`: while the
/// batch is still running and says nothing of a wait, polls it with short
/// waits, at most 20 s. Same race as `wait_until_waiting` (#178).
fn batch_until_waiting(dir: &Path, first: Output) -> Output {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut o = first;
    loop {
        let text = String::from_utf8_lossy(&o.stdout).into_owned();
        if o.status.code() != Some(5) || text.contains("WAITING") {
            return o;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no WAITING within 20 s: {text}"
        );
        let batch = text
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().find(|w| w.starts_with("b-")))
            .unwrap_or_else(|| panic!("no batch id: {text}"))
            .to_owned();
        o = prova(dir, &["wait", &batch, "--max-wait", "1s"]);
    }
}

fn start(dir: &Path) -> String {
    let o = prova(dir, &["run", "locked", "--detach", "--json"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    json(&o)["run"].as_str().unwrap().to_owned()
}

#[test]
fn lockwait_a_run_blocked_on_a_foreign_lock_waits_and_finishes_when_it_is_released() {
    let d = workspace("wait", &suite(""));
    let holder = hold(&d.join("lock"));
    let id = start(&d);
    // Wait for the supervisor to see the lock (it reads /proc/locks on its own
    // tick; under load that is late), bounded, then go past the 2 s stall
    // budget: not stalled, still running. Issue #178: a single snapshot after
    // a fixed 4 s missed the waiting state on a loaded machine.
    let s = wait_until_waiting(&d, &id);
    assert_eq!(s["waiting"]["holder_pid"], holder.pid());
    let w = wait(&d, &id, "stall", "3s");
    let s2 = json(&w);
    assert_eq!(w.status.code(), Some(5), "still running, not a stall: {s2}");
    assert_eq!(s2["reason"], "running");
    let cmd = s2["waiting"]["holder_command"].as_str().unwrap();
    assert!(cmd.starts_with("flock -x "), "{cmd}");
    // Status says so, in words an agent can act on.
    let st = prova(&d, &["status", &id]);
    let text = String::from_utf8_lossy(&st.stdout).into_owned();
    assert!(
        text.contains(&format!("waiting: lock held by pid {}", holder.pid())),
        "{text}"
    );
    // `--until done` goes on waiting, within --max-wait.
    let w = wait(&d, &id, "done", "2s");
    assert_eq!(w.status.code(), Some(5), "{}", json(&w));
    // Released: the run completes, and its verdict is what `--until done` returns.
    drop(holder);
    let done = wait(&d, &id, "done", "20s");
    let s = json(&done);
    assert_eq!(done.status.code(), Some(0), "{s}");
    assert_eq!(s["outcome"], "passed");
    assert!(
        s["lock_waited_ms"].as_u64().unwrap() >= 1000,
        "the wait is recorded: {s}"
    );
}

#[test]
fn lockwait_a_lock_wait_past_lock_wait_max_ends_errored_with_the_holder() {
    // kill_after 2 s is paused while waiting; the ceiling is its own.
    let d = workspace(
        "ceiling",
        &suite("kill_after = \"60s\"\nlock_wait_max = \"2s\""),
    );
    let holder = hold(&d.join("lock"));
    let id = start(&d);
    let done = wait(&d, &id, "done", "20s");
    let s = json(&done);
    assert_eq!(s["outcome"], "errored", "{s}");
    assert_eq!(s["status"], "aborted", "{s}");
    let why = s["detail"].as_str().unwrap();
    assert!(
        why.starts_with(&format!("lock held by pid {}", holder.pid())),
        "{why}"
    );
    drop(holder);
}

#[test]
fn lockwait_the_ceiling_defaults_to_four_times_kill_after_and_kill_after_does_not_run_while_waiting()
 {
    let d = workspace("default", &suite("kill_after = \"2s\""));
    let holder = hold(&d.join("lock"));
    let id = start(&d);
    // 2 s of kill_after has long passed when this returns: it was not the limit.
    let w = wait(&d, &id, "done", "4s");
    assert_eq!(
        w.status.code(),
        Some(5),
        "waiting, not killed: {}",
        json(&w)
    );
    let done = wait(&d, &id, "done", "20s");
    let s = json(&done);
    let why = s["detail"].as_str().unwrap();
    assert!(why.starts_with("lock held by pid"), "{why}");
    assert_eq!(s["outcome"], "errored");
    drop(holder);
}

#[test]
fn lockwait_a_lock_held_by_the_runs_own_child_is_a_deadlock_and_still_stalls() {
    // The child takes the lock and says so; the run's own foreground process
    // then blocks on it. The holder is inside the run: nothing to wait for.
    let toml = "[suite.locked]\nrun = \"mkfifo f; flock -x lock sh -c 'echo held > f; exec sleep 60' & read x < f; flock -x lock echo never\"\nstall_after = \"1s\"\n";
    let d = workspace("own", toml);
    let id = start(&d);
    let w = wait(&d, &id, "stall", "20s");
    let s = json(&w);
    assert_eq!(w.status.code(), Some(3), "stalled, as before: {s}");
    assert_eq!(s["reason"], "stall");
    assert!(s.get("waiting").is_none(), "{s}");
    prova(&d, &["cancel", &id]);
    wait(&d, &id, "done", "20s");
}

// ---------------------------------------------------------------- experiments

fn sh(dir: &Path, script: &str) {
    assert!(
        Command::new("sh")
            .args(["-c", script])
            .current_dir(dir)
            .status()
            .unwrap()
            .success(),
        "{script}"
    );
}

/// A git repo whose workload is `body`, with a tracked `note` file a
/// candidate can change.
fn repo(name: &str, body: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("prova-lwx-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("work.sh"), format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::write(d.join("note"), "1").unwrap();
    std::fs::write(
        d.join("other.sh"),
        "#!/bin/sh\necho '{\"metric\":\"score\",\"value\":5000}'\n",
    )
    .unwrap();
    std::fs::write(d.join(".gitignore"), ".prova/\ncount\n").unwrap();
    sh(
        &d,
        "chmod +x work.sh other.sh && git init -q && git -c user.email=t@t -c user.name=t add -A && git -c user.email=t@t -c user.name=t commit -qm base",
    );
    d
}

fn new_exp(d: &Path, name: &str, extra: &[&str]) {
    new_exp_cmd(d, name, extra, "./work.sh");
}

fn new_exp_cmd(d: &Path, name: &str, extra: &[&str], command: &str) {
    let mut a = vec!["exp", "new", name, "--hypothesis", "h", "--warmup", "0"];
    a.extend_from_slice(extra);
    a.extend_from_slice(&["--", command]);
    let o = prova(d, &a);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

fn candidate_and_run(d: &Path, name: &str, note: &str) -> serde_json::Value {
    std::fs::write(d.join("note"), note).unwrap();
    let c = prova(d, &["exp", "candidate", name]);
    assert!(c.status.success(), "{}", String::from_utf8_lossy(&c.stderr));
    json(&prova(d, &["exp", "run", name, "--json"]))
}

fn caveats(r: &serde_json::Value) -> Vec<String> {
    r["comparison"]["result"]["caveats"]
        .as_array()
        .map(|a| a.iter().map(|c| c.as_str().unwrap().to_owned()).collect())
        .unwrap_or_default()
}

#[test]
fn lockwait_a_trial_that_waits_on_a_foreign_lock_is_not_killed_and_its_wall_time_leaves_the_wait_out()
 {
    let lock = std::env::temp_dir().join(format!("prova-lwx-lock-{}", std::process::id()));
    let d = repo("trial", &format!("flock -x {} sleep 0.2", lock.display()));
    // The first trial's limit is 2 s; the lock is held for 5.
    new_exp(
        &d,
        "e",
        &[
            "--trials",
            "5",
            "--min-trials",
            "5",
            "--max-trials",
            "5",
            "--kill-after",
            "2s",
            "--min-effect",
            "20%",
        ],
    );
    let holder = hold_for(&lock, 5);
    let r = candidate_and_run(&d, "e", "2");
    drop(holder);
    assert_eq!(
        r["comparison"]["status"], "decided",
        "the trial that waited was not killed: {r}"
    );
    let base = r["comparison"]["result"]["primary"]["baseline_median"]
        .as_f64()
        .unwrap();
    assert!(
        base < 1500.0,
        "wall_ms is the work (0.2 s), not the 5 s wait: {base}"
    );
    let said = caveats(&r)
        .into_iter()
        .find(|c| c.contains("waited on a file lock"))
        .unwrap_or_else(|| panic!("the comparison says a trial waited: {r}"));
    assert!(said.contains("trial(s)"), "{said}");
    // No warmup here: nothing is said of one.
    assert!(!said.contains("warmup"), "{said}");
    let st = prova(&d, &["exp", "status", "e"]);
    let out = String::from_utf8_lossy(&st.stdout).into_owned();
    assert!(
        out.find("caveat: ").unwrap() < out.rfind("next:").unwrap()
            && out.contains("waited on a file lock"),
        "{out}"
    );
    // The trial's own log says how long and on whom: the hint is true.
    let log = prova(&d, &["exp", "log", "e", "1"]);
    let log = String::from_utf8_lossy(&log.stdout).into_owned();
    assert!(
        log.contains("prova: waited ") && log.contains(" ms on a lock (held by pid "),
        "{log}"
    );
}

/// RC1 of 0.4.0: the caveat counted a warmup trial's wait with the scored
/// ones. A warmup's time is no sample; the caveat says how many were warmup.
#[test]
fn lockwait_a_warmup_trial_that_waited_is_said_to_be_warmup() {
    let lock = std::env::temp_dir().join(format!("prova-lwx-wlock-{}", std::process::id()));
    let d = repo("warmup", &format!("flock -x {} sleep 0.2", lock.display()));
    let o = prova(
        &d,
        &[
            "exp",
            "new",
            "w",
            "--hypothesis",
            "h",
            "--warmup",
            "1",
            "--trials",
            "5",
            "--min-trials",
            "5",
            "--max-trials",
            "5",
            "--kill-after",
            "2s",
            "--min-effect",
            "20%",
            "--",
            "./work.sh",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let holder = hold_for(&lock, 5);
    let r = candidate_and_run(&d, "w", "2");
    drop(holder);
    let said = caveats(&r)
        .into_iter()
        .find(|c| c.contains("waited on a file lock"))
        .unwrap_or_else(|| panic!("the comparison says a trial waited: {r}"));
    assert!(said.starts_with("1 trial(s) (1 of them warmup"), "{said}");
}

#[test]
fn lockwait_a_baseline_that_moved_since_an_earlier_comparison_of_it_is_a_caveat() {
    let vals = std::env::temp_dir().join(format!("prova-lwx-vals-{}", std::process::id()));
    std::fs::write(&vals, "100").unwrap();
    let d = repo(
        "history",
        &format!(
            "echo \"{{\\\"metric\\\":\\\"score\\\",\\\"value\\\":$(cat {})}}\"",
            vals.display()
        ),
    );
    let flags = [
        "--metric",
        "score",
        "--better",
        "lower",
        "--trials",
        "5",
        "--min-trials",
        "5",
        "--max-trials",
        "5",
        "--min-effect",
        "10%",
    ];
    // An earlier comparison of the same baseline commit, but of another
    // command: not history for this one (its numbers are another workload's).
    new_exp_cmd(&d, "other", &flags, "./other.sh");
    candidate_and_run(&d, "other", "9");
    new_exp(&d, "e1", &flags);
    let first = candidate_and_run(&d, "e1", "2");
    assert!(
        !caveats(&first)
            .iter()
            .any(|c| c.contains("baseline's score")),
        "no history, no caveat: {first}"
    );
    let first_id = first["comparison"]["id"].as_str().unwrap().to_owned();
    // The same baseline commit, measured on a busier machine.
    std::fs::write(&vals, "300").unwrap();
    new_exp(&d, "e2", &flags);
    let second = candidate_and_run(&d, "e2", "3");
    let said = caveats(&second)
        .into_iter()
        .find(|c| c.contains("baseline's score"))
        .unwrap_or_else(|| panic!("a moved baseline is said: {second}"));
    assert!(said.contains(&first_id), "{said}");
    assert!(said.contains("prova exp revalidate e2"), "{said}");
    // The verdict-first `exp status` carries it, between the verdict and `next:`.
    let st = prova(&d, &["exp", "status", "e2"]);
    let out = String::from_utf8_lossy(&st.stdout).into_owned();
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].starts_with("experiment e2"), "{out}");
    let at = out.find("caveat: the baseline's score").expect(&out);
    assert!(
        out.find("REJECT").unwrap() < at && at < out.rfind("next:").unwrap(),
        "{out}"
    );
}

#[test]
fn lockwait_one_arm_far_noisier_than_the_other_is_a_caveat_without_history() {
    // The candidate reads its values from `note`: a list cycled by a counter.
    let d = repo(
        "mad",
        "n=$(cat count 2>/dev/null || echo 0); echo $((n+1)) > count; set -- $(cat note); shift $((n % $#)); echo \"{\\\"metric\\\":\\\"score\\\",\\\"value\\\":$1}\"",
    );
    new_exp(
        &d,
        "e",
        &[
            "--metric",
            "score",
            "--better",
            "lower",
            "--trials",
            "6",
            "--min-trials",
            "6",
            "--max-trials",
            "6",
            "--min-effect",
            "10%",
        ],
    );
    // The baseline's note is "1": steady. The candidate's cycles widely.
    let r = candidate_and_run(&d, "e", "100 400 30 500 90 700");
    let said = caveats(&r)
        .into_iter()
        .find(|c| c.contains("varied"))
        .unwrap_or_else(|| panic!("an arm far noisier than the other is said: {r}"));
    assert!(said.contains("candidate arm"), "{said}");
    assert!(said.contains("prova exp revalidate e"), "{said}");
}

#[test]
fn lockwait_a_batch_treats_a_waiting_suite_as_still_running_and_goes_on_when_released() {
    // Medium: a batch, a real supervisor and a real lock holder together.
    let toml = format!(
        "{}\n[suite.ok2]\nrun = \"true\"\nexpect_tests = false\n",
        suite("")
    );
    let d = workspace("batch", &toml);
    let holder = hold(&d.join("lock"));
    let o = prova(
        &d,
        &[
            "run",
            "locked",
            "ok2",
            "--until",
            "done",
            "--max-wait",
            "4s",
        ],
    );
    let o = batch_until_waiting(&d, o);
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    // Past the 1 s stall budget: not a stall (exit 3), the suite is still running.
    assert_eq!(o.status.code(), Some(5), "{text}");
    let l: Vec<&str> = text.lines().collect();
    assert!(
        l.iter()
            .any(|x| x.starts_with("WAITING") && x.contains("suite locked")),
        "{text}"
    );
    assert!(!text.contains("STALLED"), "{text}");
    assert!(l.contains(&"not run: ok2"), "{text}");
    let batch = l[0]
        .split_whitespace()
        .find(|w| w.starts_with("b-"))
        .unwrap()
        .to_owned();
    assert!(batch.starts_with("b-"), "{text}");
    assert_eq!(
        l.last().unwrap(),
        &format!("next: prova wait {batch}"),
        "{text}"
    );
    // Released: the one printed command waits for the suite, then runs the rest.
    drop(holder);
    let w = prova(&d, &["wait", &batch, "--max-wait", "60s"]);
    let t = String::from_utf8_lossy(&w.stdout).into_owned();
    assert!(t.contains("suite ok2  run "), "{t}");
    assert!(t.contains("suite locked  run "), "{t}");
}

#[test]
fn lockwait_a_batch_headline_does_not_count_a_running_or_waiting_suite_as_not_passed() {
    // `ok` runs no test: a pass with a note, not "did not pass". `locked` waits on a lock, `slow` just runs.
    let toml = "[suite.ok]\nrun = \"true\"\n\n[suite.slow]\nrun = \"sleep 5\"\nstall_after = \"1m\"\n\n[suite.locked]\nrun = \"flock -x lock true\"\nstall_after = \"2s\"\n";
    let d = workspace("headline", toml);
    let holder = hold(&d.join("lock"));
    let o = prova(
        &d,
        &["run", "ok", "locked", "--until", "done", "--max-wait", "3s"],
    );
    let o = batch_until_waiting(&d, o);
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    assert_eq!(o.status.code(), Some(5), "{text}");
    let head = text.lines().next().unwrap();
    assert!(
        head.contains("1 passed, 1 still running (waiting on a lock)"),
        "{head}"
    );
    assert!(!head.contains("did not pass"), "{head}");
    drop(holder);
    let o = prova(
        &d,
        &["run", "ok", "slow", "--until", "done", "--max-wait", "2s"],
    );
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    let head = text.lines().next().unwrap();
    assert!(head.contains("1 passed, 1 still running"), "{head}");
    assert!(
        !head.contains("waiting") && !head.contains("did not pass"),
        "{head}"
    );
}
