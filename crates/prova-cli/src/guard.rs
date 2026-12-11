//! `prova guard` (ADR 0039 §7): a Claude Code PreToolUse hook for Bash.
//! Blocks prova's output piped into another command, direct reads of the
//! store, and a `prova.toml` suite's command run without prova. Each block
//! says which prova command gives the answer.
//!
//! It reads shell code the way the shell groups it (lists, pipelines,
//! groups, substitutions, heredocs, comments), not the way a person would
//! write it on purpose to slip past: code inside quotes is not read, except
//! what a shell runs from its arguments or stdin (`sh -lc`, `eval`,
//! `script -c`, a heredoc or literal `echo` piped into `sh`) and
//! substitutions inside double quotes.
//!
//! Deliberately NOT covered (a guard against the careless, not a sandbox):
//! - two-step data flow: `prova status > f; grep x f`, `x=$(prova status);
//!   echo "$x" | grep`, `cp prova.db x.db && sqlite3 x.db`. A plain
//!   assignment of a substitution is allowed on purpose.
//! - globbed or computed paths: `sqlite3 prov?.db`, `sqlite3 $(find ...)`.
//! - a `cd` through a variable or symlink: the destination is unknown, so
//!   the suite rule keeps applying (it never allows on a guess).

use prova_core::config::shell_words;
use std::path::{Component, Path, PathBuf};

/// Why a command is blocked, with what to run instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Piped,
    /// Its stdout goes to a file or `/dev/null`: the result is never read.
    Redirected,
    Store,
    Suite {
        suite: String,
        key: String,
    },
}

impl Block {
    pub fn message(&self) -> String {
        match self {
            Block::Piped => "\
Blocked by prova guard: prova's output is piped into another command.
Read it whole: it is compact, failures first, and ends with warnings and the
`next:` command. Filtering or scripting over it drops them. Ask prova instead:
  prova run a b c --until done        several suites: a line each, the full output only for one that failed
  prova status <run>                  result, warnings, failures
  prova output <run> --tail N         the run's output
  prova history <test>                one test
  prova exp status <name>             every metric: medians, change, test once decided
  prova exp trials <name> --since N   trials after N (for polling)
  prova exp list                      every experiment's latest verdict
  prova exp wait <name> --max-wait 1h short while running, full at the end
  prova ... --json                    structured: read it whole
If a view you need is missing, say so (it is a prova bug); do not script around it."
                .to_owned(),
            Block::Redirected => "\
Blocked by prova guard: prova's output is sent to a file or /dev/null.
The final block is the result: read it whole. It is compact, failures first,
and ends with `next:`; sent away, the verdict and the warnings are never read.
  prova output <run> --tail N         the run's own log, when you want it
  prova status <run>                  the result again, any time
  prova exp export <name> --output f  an experiment's evidence, written to a file
Only prova's stdout counts: `2>&1` and `2>/dev/null` are fine, and so are
`prova completions bash > file` and `prova --help > file`."
                .to_owned(),
            Block::Store => "\
Blocked by prova guard: prova.db is prova's store, not an interface.
Read it through prova: `prova exp status <name> --json`, `prova exp trials
<name> --json`, `prova exp export <name>`, `prova status <run> --json`,
`prova history <test>`."
                .to_owned(),
            Block::Suite { suite, key } => format!(
                "\
Blocked by prova guard: `{key}` runs suite `{suite}` of prova.toml without prova.
Run it through prova, which keeps the history and reports the first failure:
  prova run {suite} --until first-failure
  prova run {suite} --select <test>
  prova run {suite} --until done
Debugging prova itself? Say so, and run the command by hand outside this tool."
            ),
        }
    }
}
/// The words that identify a suite's command when typed by hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub words: Vec<String>,
    /// Only the program with options matches (`make` alone, not `make clean`).
    pub exact: bool,
}

impl Key {
    fn matches(&self, words: &[String]) -> bool {
        if self.words.is_empty() || words.is_empty() {
            return false;
        }
        let mine = normalize(&self.words);
        candidates(words)
            .iter()
            .any(|typed| self.matches_one(&mine, typed))
    }

    fn matches_one(&self, mine: &[String], typed: &[String]) -> bool {
        let starts = |w: &[String]| w.len() >= mine.len() && w[..mine.len()] == *mine;
        // As typed, or with options left out (`make -j4 test`).
        let plain: Vec<String> = std::iter::once(typed[0].clone())
            .chain(typed[1..].iter().filter(|w| !is_option(w)).cloned())
            .collect();
        if self.exact {
            return plain == mine;
        }
        starts(typed) || starts(&plain)
    }
}

/// A command spelled one canonical way: no leading `./`, every python one
/// `python`, `run-script` as `run`.
fn normalize(words: &[String]) -> Vec<String> {
    let mut w = words.to_vec();
    let Some(first) = w.first_mut() else {
        return w;
    };
    if let Some(rest) = first.strip_prefix("./") {
        *first = rest.to_owned();
    }
    if is_python(first) {
        *first = "python".to_owned();
    } else if first.contains('/') && RUNNERS.contains(&base(first)) {
        // `.venv/bin/pytest` is `pytest`.
        *first = base(first).to_owned();
    }
    js_canonical(&mut w);
    w
}

/// One spelling for a JavaScript package manager running a script: `npm
/// t`, `npm run test`, `npm run-script test`, `pnpm test` and `yarn test`
/// all run the `test` script (RC 0.3.8 candidate 7: each passed the guard
/// for a suite `npm test`). Options are left where they are.
fn js_canonical(w: &mut Vec<String>) {
    if !w
        .first()
        .is_some_and(|p| matches!(base(p), "npm" | "pnpm" | "yarn" | "bun"))
    {
        return;
    }
    w[0] = "npm".to_owned();
    let Some(i) = (1..w.len()).find(|&i| !is_option(&w[i])) else {
        return;
    };
    match w[i].as_str() {
        "t" | "tst" => w[i] = "test".to_owned(),
        "run-script" => w[i] = "run".to_owned(),
        _ => {}
    }
    // `npm run -s test` is `npm -s test` (review of #161): options between
    // `run` and the script stay, the `run` goes.
    if w[i] == "run"
        && (i + 1..w.len())
            .find(|&j| !is_option(&w[j]))
            .is_some_and(|j| w[j] == "test")
    {
        w.remove(i);
    }
}

/// Every reading of a typed command a suite key can match: as typed, a
/// shell running a script file as that script (`bash scripts/test.sh`),
/// `python -m x` as `x`.
fn candidates(words: &[String]) -> Vec<Vec<String>> {
    let mut w = strip_valued_options(words);
    let make = matches!(base(&w[0]), "make" | "gmake");
    if make {
        // `make V=1 test`: variable assignments are not targets.
        w.retain(|x| !is_assignment(x));
    }
    let mut out = vec![normalize(&w)];
    if make {
        // `make clean test`: each target alone is a way to run it.
        for target in w[1..].iter().filter(|x| !is_option(x)) {
            out.push(normalize(&[w[0].clone(), target.clone()]));
        }
    }
    if is_shell(&w[0])
        && let Some(k) = first_operand(&w)
    {
        out.push(normalize(&w[k..]));
    }
    if is_python(&w[0])
        && let Some(m) = w.iter().position(|a| a == "-m")
        && m + 1 < w.len()
    {
        out.push(normalize(&w[m + 1..]));
    }
    out
}

/// Index of the first word after the program that is not an option (and
/// not the value of `-o`/`-O`): the script file of `bash -x run.sh`.
fn first_operand(words: &[String]) -> Option<usize> {
    let mut i = 1;
    while i < words.len() {
        match words[i].as_str() {
            "-o" | "-O" | "+o" | "+O" => i += 2,
            w if w.starts_with('-') || w.starts_with('+') => i += 1,
            _ => return Some(i),
        }
    }
    None
}

/// Options that take a value as the next word, per tool, dropped with
/// their value so the action word is found (`make -C dir test`).
fn strip_valued_options(words: &[String]) -> Vec<String> {
    let make = matches!(words.first().map(|w| base(w)), Some("make" | "gmake"));
    let valued: &[&str] = match words.first().map(|w| base(w)) {
        Some("make" | "gmake") => &[
            "-C",
            "-f",
            "-I",
            "-o",
            "-W",
            "-E",
            "--directory",
            "--file",
            "--makefile",
            "--include-dir",
            "--old-file",
            "--what-if",
            "--eval",
        ],
        Some("npm" | "pnpm" | "yarn") => &[
            "--prefix",
            "--cwd",
            "-C",
            "--dir",
            "--workspace",
            "--filter",
            "-F",
        ],
        Some("cargo") => &["--manifest-path", "--config", "-C"],
        _ => return words.to_vec(),
    };
    let mut out = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        let w = words[i].as_str();
        let number = |n: Option<&String>| {
            n.is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        };
        if i > 0
            && (valued.contains(&w) || make && matches!(w, "-j" | "-l") && number(words.get(i + 1)))
        {
            i += 2;
            continue;
        }
        out.push(words[i].clone());
        i += 1;
    }
    out
}

/// Where the hook runs: the directory of the tool call and the project root.
#[derive(Debug, Clone, Copy)]
pub struct Where<'a> {
    pub cwd: &'a Path,
    pub root: &'a Path,
}

/// The verdict on one Bash command without a location; `suites` are (name, key).
#[cfg(test)]
pub fn check(command: &str, suites: &[(String, Key)]) -> Option<Block> {
    check_with(command, suites, None)
}

/// Like [`check`], knowing where the command runs: a `cd` out of the
/// project root takes what follows out of the suite rule's reach.
pub fn check_in(command: &str, suites: &[(String, Key)], at: Where<'_>) -> Option<Block> {
    check_with(command, suites, Some(at))
}

fn check_with(command: &str, suites: &[(String, Key)], at: Option<Where<'_>>) -> Option<Block> {
    let cx = Cx {
        suites,
        root: at.map(|a| a.root),
    };
    check_depth(&cx, command, 0, at.map(|a| a.cwd.to_path_buf()))
}

struct Cx<'a> {
    suites: &'a [(String, Key)],
    root: Option<&'a Path>,
}

/// `dir` is where the command starts; `None` when unknown (the suite rule
/// then applies).
fn check_depth(cx: &Cx<'_>, command: &str, depth: usize, dir: Option<PathBuf>) -> Option<Block> {
    // The directory in force per nesting level: a `cd` in a subshell or a
    // substitution ends with it (nested pipelines are listed before the
    // pipeline that holds them).
    let mut dirs: Vec<Option<PathBuf>> = Vec::new();
    for pipeline in parse(command) {
        dirs.truncate(pipeline.level + 1);
        while dirs.len() <= pipeline.level {
            dirs.push(dirs.last().cloned().unwrap_or_else(|| dir.clone()));
        }
        let level = pipeline.level;
        let last = pipeline.stages.len().saturating_sub(1);
        for (i, stage) in pipeline.stages.iter().enumerate() {
            let words = program_words(&stage.text);
            let prova = is_prova(&words);
            // Anything but the last stage carrying prova's output: filtered.
            // (`prova completions bash | sudo tee ...` is an install.)
            if i < last
                && (stage.holds_prova
                    || prova && !prints_a_file(&words)
                    || runs_prova(&words, depth))
            {
                return Some(Block::Piped);
            }
            // `prova status > >(grep x)`: its output goes into a command.
            if stage.sinks && (prova && !prints_a_file(&words) || runs_prova(&words, depth)) {
                return Some(Block::Piped);
            }
            // `prova run unit > out.txt`, `>/dev/null 2>&1`: the result is
            // sent where nobody reads it. Only stdout counts (`2>&1` and
            // `2>/dev/null` stay), and `prova completions > file` is an
            // install, not a result.
            if (stage.holds_prova || prova && !prints_a_file(&words) || runs_prova(&words, depth))
                && redirects_stdout(&stage.text)
            {
                return Some(Block::Redirected);
            }
            let Some(program) = words.first() else {
                continue;
            };
            // `echo $(prova status)`: its output is another command's
            // arguments. A plain assignment (`x=$(prova status)`) is not:
            // the later use of `$x` is a two-step flow the guard cannot
            // follow.
            if stage.consumed
                && !prova
                && !matches!(
                    base(program),
                    "export" | "local" | "declare" | "readonly" | "typeset"
                )
            {
                return Some(Block::Piped);
            }
            if prova {
                continue;
            }
            if pipeline.stages.len() == 1 {
                dirs[level] = changed_dir(&words, dirs[level].take());
            }
            // `sh -c '...'`, `eval '...'`: the script is code too.
            if depth < 4 {
                let script = embedded_script(&words).or_else(|| {
                    (i == last && reads_stdin_script(&words))
                        .then(|| stdin_script(&pipeline, i))
                        .filter(|s| !s.trim().is_empty())
                });
                if let Some(script) = script
                    && let Some(b) = check_depth(cx, &script, depth + 1, dirs[level].clone())
                {
                    return Some(b);
                }
            }
            if (STORE_READERS.contains(&base(program)) || is_python(program))
                && (words
                    .iter()
                    .any(|w| STORE_FILES.iter().any(|f| w.contains(f)))
                    || STORE_FILES.iter().any(|f| pipeline.heredoc.contains(f)))
            {
                return Some(Block::Store);
            }
            let effective = effective_dir(&words, dirs[level].clone());
            let outside = cx
                .root
                .zip(effective.as_deref())
                .is_some_and(|(root, d)| !d.starts_with(root));
            if outside || is_listing(&words) {
                continue;
            }
            for (suite, key) in cx.suites {
                if key.matches(&words) {
                    return Some(Block::Suite {
                        suite: suite.clone(),
                        key: key.words.join(" "),
                    });
                }
            }
        }
    }
    None
}

/// The files of prova's store (`prova.db` per repository, `catalog.db` in
/// the prova home, and their `-wal`/`-shm` companions by substring).
const STORE_FILES: &[&str] = &["prova.db", "catalog.db"];

/// Flags and subcommands that make a test tool list, describe or version
/// itself without running a test. Kept explicit and small on purpose.
fn is_listing(words: &[String]) -> bool {
    const FLAGS: &[&str] = &[
        "--help",
        "--version",
        "--list",
        "-list",
        "--collect-only",
        "--co",
        "--listTests",
        "--list-tests",
    ];
    if words.iter().any(|w| FLAGS.contains(&w.as_str())) {
        return true;
    }
    // `bash -n script` only parses the script: it runs nothing.
    if is_shell(&words[0]) {
        let k = first_operand(words).unwrap_or(words.len());
        if words[1..k].iter().any(|w| {
            w.starts_with('-')
                && !w.starts_with("--")
                && w[1..].chars().all(|c| c.is_ascii_alphabetic())
                && w.contains('n')
        }) {
            return true;
        }
    }
    // `-h` alone is help; with other words it may mean something else, and
    // `-V` is verbose for `ctest` and `mvn` (they run tests).
    if words.len() == 2 && words[1] == "-h" {
        return true;
    }
    // `make -n` prints the recipes and runs none; `make -q` only asks
    // whether the target is up to date.
    if matches!(words.first().map(|w| base(w)), Some("make" | "gmake"))
        && words.iter().any(|w| {
            matches!(
                w.as_str(),
                "-n" | "--dry-run" | "--just-print" | "--recon" | "-q" | "--question"
            )
        })
    {
        return true;
    }
    // `go test -c` builds the test binary; `go test -run '^$' -bench .`
    // runs benchmarks and no test (RC 0.3.8 candidate 7: both blocked).
    // Words after `-args` go to the test binary, not to `go test`.
    let go: Vec<&String> = words.iter().take_while(|w| *w != "-args").collect();
    if words.first().map(|w| base(w)) == Some("go")
        && words.get(1).map(String::as_str) == Some("test")
        && (go.iter().any(|w| *w == "-c")
            || go
                .iter()
                .any(|w| matches!(w.as_str(), "-run=^$" | "--run=^$"))
            || go
                .windows(2)
                .any(|p| matches!(p[0].as_str(), "-run" | "--run") && p[1] == "^$"))
    {
        return true;
    }
    let plain: Vec<&str> = words
        .iter()
        .map(String::as_str)
        .filter(|w| !is_option(w))
        .collect();
    plain
        .windows(2)
        .any(|p| matches!(p, ["nextest" | "vitest", "list"]))
}

/// The directory after a `cd` / `pushd` (lexically; no filesystem access),
/// `None` when it cannot be told: no operand, `-`, a variable or a
/// substitution, `popd`.
fn changed_dir(words: &[String], current: Option<PathBuf>) -> Option<PathBuf> {
    match words.first().map(|w| base(w)) {
        Some("cd" | "pushd") => {}
        Some("popd") => return None,
        _ => return current,
    }
    let arg = words[1..]
        .iter()
        .find(|w| !(w.starts_with('-') && w.len() > 1))?;
    resolve_dir(arg, current)
}

/// `arg` as a directory from `current` (lexically; no filesystem access).
fn resolve_dir(arg: &str, current: Option<PathBuf>) -> Option<PathBuf> {
    if arg == "-" || arg.contains(['$', '`']) || arg.contains("SUBST") {
        return None;
    }
    let target = match arg.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            let home = std::env::var_os("HOME")?;
            PathBuf::from(home).join(rest.trim_start_matches('/'))
        }
        Some(_) => return None,
        None => PathBuf::from(arg),
    };
    let full = if target.is_absolute() {
        target
    } else {
        current?.join(target)
    };
    let mut out = PathBuf::new();
    for part in full.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    Some(out)
}

/// Where a suite tool runs given its own directory options (`make -C dir`,
/// `cargo --manifest-path dir/Cargo.toml`, `npm --prefix dir`).
fn effective_dir(words: &[String], mut dir: Option<PathBuf>) -> Option<PathBuf> {
    let tool = words.first().map(|w| base(w))?;
    let (flags, manifest): (&[&str], bool) = match tool {
        "make" | "gmake" => (&["-C", "--directory"], false),
        "cargo" => (&["--manifest-path"], true),
        "npm" | "pnpm" | "yarn" => (&["--prefix", "--cwd", "--dir"], false),
        _ => return dir,
    };
    let mut i = 1;
    while i < words.len() {
        let w = words[i].clone();
        let value = if flags.contains(&w.as_str()) {
            i += 1;
            words.get(i).cloned()
        } else if let Some(v) = flags.iter().find_map(|f| w.strip_prefix(&format!("{f}="))) {
            Some(v.to_owned())
        } else if tool.ends_with("make") && w.starts_with("-C") && w.len() > 2 {
            Some(w[2..].to_owned())
        } else {
            None
        };
        if let Some(v) = value {
            let target = if manifest {
                match Path::new(&v).parent() {
                    Some(p) if !p.as_os_str().is_empty() => p.to_string_lossy().into_owned(),
                    _ => ".".to_owned(),
                }
            } else {
                v
            };
            dir = resolve_dir(&target, dir);
        }
        i += 1;
    }
    dir
}

fn is_shell(program: &str) -> bool {
    matches!(base(program), "sh" | "bash" | "zsh" | "dash")
}

/// `python`, `python3`, `python3.12`.
fn is_python(program: &str) -> bool {
    base(program)
        .strip_prefix("python")
        .is_some_and(|r| r.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// Index of the `-c` word of a shell: a cluster of short flags holding `c`
/// (`-c`, `-lc`, `-ec`, `-xc`), before the first operand. `-o NAME` is
/// skipped.
fn c_flag(words: &[String]) -> Option<usize> {
    let mut i = 1;
    while i < words.len() {
        let w = words[i].as_str();
        match w {
            "-o" | "-O" | "+o" | "+O" => i += 2,
            _ if w.starts_with("--") => i += 1,
            _ if w.len() > 1
                && w.starts_with('-')
                && w[1..].chars().all(|c| c.is_ascii_alphabetic()) =>
            {
                if w.contains('c') {
                    return Some(i);
                }
                i += 1;
            }
            _ if w.starts_with('+') => i += 1,
            _ => return None,
        }
    }
    None
}

/// The shell code a command runs from its arguments: `sh -lc '...'`,
/// `script -qc '...' /dev/null`, `eval ...` (its words joined).
fn embedded_script(words: &[String]) -> Option<String> {
    let program = base(words.first()?);
    if is_shell(program) || program == "script" {
        return words.get(c_flag(words)? + 1).cloned();
    }
    (program == "eval").then(|| words[1..].join(" "))
}

/// A shell with no script and no `-c`: it reads its code from stdin.
fn reads_stdin_script(words: &[String]) -> bool {
    words.first().is_some_and(|p| is_shell(p))
        && c_flag(words).is_none()
        && (words.iter().any(|w| w == "-s") || first_operand(words).is_none())
}

/// What is fed to a shell on stdin in a pipeline: its heredoc body, a
/// here-string, and the literal arguments of `echo` / `printf` stages
/// before it. Anything computed (`cat file | sh`) is out of reach.
fn stdin_script(pipeline: &Pipeline, at: usize) -> String {
    let mut script = pipeline.heredoc.clone();
    let raw = shell_words(&pipeline.stages[at].text);
    if let Some(p) = raw.iter().position(|w| w == "<<<")
        && let Some(text) = raw.get(p + 1)
    {
        script.push('\n');
        script.push_str(text);
    }
    for stage in &pipeline.stages[..at] {
        let words = program_words(&stage.text);
        if matches!(words.first().map(|p| base(p)), Some("echo" | "printf")) {
            let body: Vec<&str> = words[1..]
                .iter()
                .map(String::as_str)
                .filter(|a| !(a.starts_with('-') && a.len() <= 3))
                .collect();
            script.push('\n');
            script.push_str(&body.join(" ").replace("\\n", "\n"));
        }
    }
    script
}

/// Does running this command run prova (non-trivially) inside a script
/// argument: `bash -lc 'prova status'`, `eval prova status`?
fn runs_prova(words: &[String], depth: usize) -> bool {
    if depth >= 4 {
        return false;
    }
    embedded_script(words).is_some_and(|script| {
        parse(&script).iter().any(|p| {
            p.stages.iter().any(|s| {
                let w = program_words(&s.text);
                s.holds_prova || is_prova(&w) && !prints_a_file(&w) || runs_prova(&w, depth + 1)
            })
        })
    })
}

/// prova subcommands whose output is meant for another program or is not a
/// result: completions, the version, and help at any depth (`prova run
/// --help`). Words after `--` belong to the command prova runs.
fn prints_a_file(words: &[String]) -> bool {
    let ours = words.iter().take_while(|w| *w != "--").skip(1);
    matches!(
        words.get(1).map(String::as_str),
        Some("completions" | "--version" | "-V" | "--help" | "-h" | "help")
    ) || ours
        .into_iter()
        .any(|w| matches!(w.as_str(), "--help" | "-h"))
}

/// Does the stage send its stdout to a file or `/dev/null` (`>`, `>>`, `>|`,
/// `&>`, `1>`, `>&file`)? Not `2>&1`, `2>file` or `>&2`. Quoted text is
/// not read.
fn redirects_stdout(text: &str) -> bool {
    let c: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '\\' => i += 2,
            '\'' => {
                i += 1;
                while i < c.len() && c[i] != '\'' {
                    i += 1;
                }
                i += 1;
            }
            '"' => {
                i += 1;
                while i < c.len() && c[i] != '"' {
                    if c[i] == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            '>' => {
                // The file descriptor: the digits before it, when they
                // stand alone (`2>`), not the end of a word (`x2>`).
                let mut s = i;
                while s > 0 && c[s - 1].is_ascii_digit() {
                    s -= 1;
                }
                let fd: String = if s == 0 || c[s - 1].is_whitespace() {
                    c[s..i].iter().collect()
                } else {
                    String::new()
                };
                if fd.is_empty() && i > 0 && c[i - 1] == '&' {
                    return true;
                }
                let mut k = i + 1;
                if matches!(c.get(k), Some('>' | '|')) {
                    k += 1;
                }
                if !fd.is_empty() && fd != "1" {
                    i = k;
                    continue;
                }
                // `>&2` and `1>&2` copy a descriptor; `>&file` is a file.
                if c.get(k) == Some(&'&')
                    && c.get(k + 1)
                        .is_some_and(|n| n.is_ascii_digit() || *n == '-')
                {
                    i = k + 1;
                    continue;
                }
                return true;
            }
            _ => i += 1,
        }
    }
    false
}

/// Programs that read a database or run code that may (`sqlite3 prova.db`,
/// `python3 - <<EOF ... prova.db`). Text tools (`grep`, `cat`) are left
/// out: searching docs for the word is not reading the store.
const STORE_READERS: &[&str] = &[
    "sqlite3",
    "sqlite",
    "litecli",
    "duckdb",
    "datasette",
    "python",
    "python3",
    "node",
    "deno",
    "bun",
    "ruby",
    "perl",
    "strings",
    "xxd",
    "hexdump",
    "od",
];

/// Programs whose first word after options is the action (`go test`).
const MULTI: &[&str] = &[
    "go",
    "cargo",
    "npm",
    "pnpm",
    "yarn",
    "bun",
    "make",
    "gmake",
    "dotnet",
    "mvn",
    "./mvnw",
    "mvnw",
    "gradle",
    "./gradlew",
    "gradlew",
    "deno",
    "mix",
    "swift",
    "bundle",
    "rake",
    "just",
    "task",
    "tox",
    "nox",
    "bazel",
    "composer",
    "zig",
    "dart",
    "flutter",
    "sbt",
    "lein",
    "stack",
    "cabal",
];

/// Actions that take what they run as the next word (`npm run test`).
const RUNS_NEXT: &[&str] = &["run", "exec", "task", "x", "run-script"];

/// Test runners: the program alone is the suite's tool.
const RUNNERS: &[&str] = &[
    "pytest",
    "py.test",
    "jest",
    "vitest",
    "mocha",
    "ava",
    "phpunit",
    "rspec",
    "ctest",
    "playwright",
    "cypress",
    "karma",
];

/// The words that identify a suite's command when an agent types it by
/// hand: `go test`, `npm run test`, `pytest`, `python -m pytest`, `uv run
/// pytest`; the whole first command for anything else (`./run-tests.sh
/// --ci`). Taken from the last command of the line (after `cd x &&`).
pub fn suite_key(run: &str) -> Key {
    suite_key_depth(run, 0)
}

fn suite_key_depth(run: &str, depth: usize) -> Key {
    let none = Key {
        words: Vec::new(),
        exact: false,
    };
    let Some(words) = parse(run)
        .into_iter()
        .filter_map(|p| p.stages.into_iter().next())
        .map(|s| program_words(&s.text))
        .rfind(|w| w.first().is_some_and(|p| !SETUP.contains(&p.as_str())))
    else {
        return none;
    };
    let words = strip_valued_options(&words);
    let prog = words[0].as_str();
    let args: Vec<&String> = words[1..].iter().filter(|w| !is_option(w)).collect();
    let key = |words: Vec<String>, exact: bool| Key { words, exact };
    if MULTI.contains(&prog) {
        let mut k = match args.first() {
            // `make` alone: only `make` alone is the suite.
            None => key(vec![prog.to_owned()], true),
            Some(a) if RUNS_NEXT.contains(&a.as_str()) => key(
                normalize(
                    &std::iter::once(prog.to_owned())
                        .chain(args.iter().take(2).map(|s| s.to_string()))
                        .collect::<Vec<_>>(),
                ),
                false,
            ),
            Some(a) => key(vec![prog.to_owned(), a.to_string()], false),
        };
        js_canonical(&mut k.words);
        return k;
    }
    if RUNNERS.contains(&base(prog)) {
        return key(vec![prog.to_owned()], false);
    }
    if is_shell(prog) {
        if let Some(i) = c_flag(&words) {
            return match words.get(i + 1) {
                Some(script) if depth < 4 => suite_key_depth(script, depth + 1),
                _ => none,
            };
        }
        // A shell running a script file: the script is the suite.
        return match first_operand(&words) {
            Some(k) => key(normalize(&words[k..]).into_iter().take(1).collect(), false),
            None => none,
        };
    }
    if is_python(prog)
        && let Some(i) = words.iter().position(|w| w == "-m")
    {
        return match words.get(i + 1) {
            Some(m) if RUNNERS.contains(&m.as_str()) => key(vec![m.clone()], false),
            Some(m) => key(vec!["python".into(), "-m".into(), m.clone()], false),
            None => none,
        };
    }
    if is_python(prog) || prog == "node" {
        // The script, not the interpreter's flags (`python -u run.py`).
        let prog = if prog == "node" { prog } else { "python" };
        return match args.first() {
            Some(script) => key(vec![prog.to_owned(), script.to_string()], false),
            None => none,
        };
    }
    key(words, false)
}

/// Commands that prepare rather than test (`cd x && npm test`).
const SETUP: &[&str] = &[
    "cd", "rm", "mkdir", "export", "set", "true", ":", "echo", "printf", "test", "[", "source",
    ".", "unset", "trap", "ulimit", "umask", "pushd", "popd",
];

/// An option word: `-x`, `--flag`, or a cargo toolchain (`+nightly`).
fn is_option(w: &str) -> bool {
    w.starts_with('-') || w.starts_with('+')
}

fn base(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

fn is_prova(words: &[String]) -> bool {
    words.first().is_some_and(|p| base(p) == "prova")
}

/// A simple command's words from the program on: leading variable
/// assignments, shell keywords and wrappers (`sudo`, `env`, `time`,
/// `timeout 60`, ...) are dropped, redirections too.
fn program_words(stage: &str) -> Vec<String> {
    let mut here_string = false;
    let mut words: Vec<String> = shell_words(stage)
        .into_iter()
        .filter(|w| {
            // The word after `<<<` is the here-string, not an argument.
            let skip = std::mem::replace(&mut here_string, w == "<<<");
            !skip && !is_redirection(w)
        })
        .collect();
    // `COMPLETE=fish prova | source`, the line `prova --help` prints: the
    // shell asking prova for its completion script, read as `prova
    // completions` (RC 0.3.8 candidate 2: blocked as piped output).
    let mut completes = false;
    loop {
        let Some(first) = words.first() else {
            return words;
        };
        let skip = if is_assignment(first) {
            completes |= first.starts_with("COMPLETE=");
            1
        } else {
            match base(first) {
                "do" | "then" | "else" | "elif" | "if" | "while" | "until" | "!" => 1,
                // Wrappers that run their argument: `xargs -n1 prova`,
                // `npx prova`, `pnpm exec prova`.
                "xargs" => skip_opts(
                    &words,
                    1,
                    &[
                        "-I",
                        "-n",
                        "-P",
                        "-L",
                        "-d",
                        "-E",
                        "-s",
                        "-a",
                        "-l",
                        "--max-args",
                        "--max-procs",
                        "--delimiter",
                        "--arg-file",
                    ],
                ),
                // A project's environment runs its argument: `uv run pytest`.
                "uv" | "poetry" | "pipenv" | "pdm" | "hatch"
                    if words.get(1).map(String::as_str) == Some("run") =>
                {
                    skip_opts(
                        &words,
                        2,
                        &[
                            "--with",
                            "-p",
                            "--python",
                            "--group",
                            "--extra",
                            "--directory",
                            "--project",
                            "--env-file",
                            "--package",
                        ],
                    )
                }
                "npx" | "bunx" | "pnpx" | "uvx" => {
                    1 + words[1..].iter().take_while(|w| w.starts_with('-')).count()
                }
                "npm" | "pnpm" | "yarn" | "bun"
                    if matches!(words.get(1).map(String::as_str), Some("exec" | "dlx" | "x")) =>
                {
                    2 + words[2..].iter().take_while(|w| w.starts_with('-')).count()
                }
                "sudo" => skip_opts(
                    &words,
                    1,
                    &[
                        "-u", "-g", "-h", "-p", "-C", "-r", "-t", "-U", "-D", "-R", "-T",
                    ],
                ),
                "time" => skip_opts(&words, 1, &["-f", "-o", "--format", "--output"]),
                "nice" => skip_opts(&words, 1, &["-n", "--adjustment"]),
                "nohup" | "command" | "builtin" => skip_opts(&words, 1, &[]),
                "exec" => skip_opts(&words, 1, &["-a"]),
                "env" => {
                    let mut j = 1;
                    while j < words.len() {
                        let w = words[j].as_str();
                        if matches!(w, "-u" | "-C" | "-S" | "--unset" | "--chdir") {
                            j += 2;
                        } else if w.starts_with('-') || is_assignment(w) {
                            j += 1;
                        } else {
                            break;
                        }
                    }
                    j
                }
                // `timeout [-s SIG] 60 cmd`: options, then the duration.
                "timeout" => skip_opts(&words, 1, &["-s", "-k", "--signal", "--kill-after"]) + 1,
                "stdbuf" => skip_opts(&words, 1, &["-i", "-o", "-e"]),
                _ => {
                    if completes && words.len() == 1 && is_prova(&words) {
                        words.push("completions".to_owned());
                    }
                    return words;
                }
            }
        };
        words.drain(..skip.min(words.len()));
    }
}

/// Index of the first word from `start` that is not an option or an
/// option's value (`valued` take the next word).
fn skip_opts(words: &[String], start: usize, valued: &[&str]) -> usize {
    let mut j = start;
    while j < words.len() && words[j].starts_with('-') {
        j += if valued.contains(&words[j].as_str()) {
            2
        } else {
            1
        };
    }
    j
}

fn is_assignment(w: &str) -> bool {
    w.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !name.starts_with(|c: char| c.is_ascii_digit())
    })
}

/// `2>&1`, `>/dev/null`, `<in`, `&>log`: not words of the command.
fn is_redirection(w: &str) -> bool {
    let w = w.trim_start_matches(|c: char| c.is_ascii_digit());
    w.starts_with('>') || w.starts_with('<') || w.starts_with("&>")
}

/// One stage of a pipeline: its text (quotes kept for `shell_words`;
/// groups and substitutions replaced by a placeholder word), and whether a
/// group or process substitution in it runs prova.
#[derive(Debug, Default)]
struct Stage {
    text: String,
    holds_prova: bool,
    /// A command or process substitution in it runs prova, so prova's
    /// output becomes this command's arguments or input.
    consumed: bool,
    /// Its output goes into a process substitution (`> >(grep x)`).
    sinks: bool,
    /// Heredocs opened by this command (indices into the parser's bodies).
    heredocs: Vec<usize>,
}

#[derive(Debug, Default)]
struct Pipeline {
    /// Nesting depth: 0 for the line itself, +1 inside a subshell group or
    /// a substitution (a `cd` there does not leave it).
    level: usize,
    stages: Vec<Stage>,
    /// Heredoc bodies fed to this pipeline (data, never commands).
    heredoc: String,
}

/// Every pipeline of a shell line, nested ones (groups, substitutions)
/// listed too.
fn parse(code: &str) -> Vec<Pipeline> {
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    let mut parser = Parser {
        chars: &chars,
        out: &mut out,
        level: 0,
        depth: 0,
        pending: Vec::new(),
        bodies: Vec::new(),
    };
    parser.list(&mut i, None);
    let bodies = parser.bodies;
    // A heredoc body belongs to the command that opened it.
    for pipeline in &mut out {
        for stage in &pipeline.stages {
            for &id in &stage.heredocs {
                pipeline.heredoc.push_str(&bodies[id]);
            }
        }
    }
    out
}

/// Where the `((`...`))` arithmetic command starting at `at` ends (after
/// its `))`), or `None` when the parentheses close some other way.
fn arithmetic_end(c: &[char], at: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = at;
    while i < c.len() {
        match c[i] {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return (i > at + 1 && c[i - 1] == ')').then_some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Nesting the parser follows; deeper input is skipped to its closer.
const MAX_DEPTH: usize = 64;

struct Parser<'a> {
    chars: &'a [char],
    out: &'a mut Vec<Pipeline>,
    level: usize,
    depth: usize,
    /// Heredocs opened and not yet read: (id, tag). The body follows the
    /// next newline, which may be outside the group that opened it.
    pending: Vec<(usize, String)>,
    bodies: Vec<String>,
}

/// Words that open and close a compound command.
const OPENERS: &[&str] = &["if", "for", "while", "until", "case", "select"];
const CLOSERS: &[&str] = &["fi", "done", "esac"];

/// The keyword a stage starts with, past `then` / `do` / `else`.
fn leading_keyword(text: &str) -> Option<String> {
    shell_words(text).into_iter().find(|w| {
        !matches!(
            w.as_str(),
            "then" | "do" | "else" | "elif" | "!" | "{" | "time"
        )
    })
}

impl Parser<'_> {
    /// A nested list: a subshell, a substitution.
    fn nested(&mut self, i: &mut usize, until: char) -> bool {
        self.level += 1;
        let holds = self.descend(i, until);
        self.level -= 1;
        holds
    }

    /// A list inside a list, past `MAX_DEPTH` skipped to its closer.
    fn descend(&mut self, i: &mut usize, until: char) -> bool {
        if self.depth >= MAX_DEPTH {
            let open = match until {
                ')' => Some('('),
                '}' => Some('{'),
                _ => None,
            };
            let mut nest = 0usize;
            while *i < self.chars.len() {
                let ch = self.chars[*i];
                *i += 1;
                if Some(ch) == open {
                    nest += 1;
                } else if ch == until {
                    if nest == 0 {
                        break;
                    }
                    nest -= 1;
                }
            }
            return false;
        }
        self.depth += 1;
        let holds = self.list(i, Some(until));
        self.depth -= 1;
        holds
    }

    /// Reads a list until `until` (`)`, `}` or a backquote) or the end;
    /// returns whether any command in it runs prova.
    fn list(&mut self, i: &mut usize, until: Option<char>) -> bool {
        let c = self.chars;
        let mut pipeline = Pipeline::default();
        let mut stage = Stage::default();
        let mut any_prova = false;
        // Per open compound command (`if`, `for`, ...): does it run prova.
        let mut compound: Vec<bool> = Vec::new();
        let at_word_start = |s: &Stage| s.text.is_empty() || s.text.ends_with(char::is_whitespace);
        let finish_stage = |stage: &mut Stage, pipeline: &mut Pipeline| {
            if !stage.text.trim().is_empty() || stage.holds_prova {
                pipeline.stages.push(std::mem::take(stage));
            }
            *stage = Stage::default();
        };
        macro_rules! finish_pipeline {
            () => {{
                finish_stage(&mut stage, &mut pipeline);
                // `done | grep`: the loop's output is piped, prova's if
                // prova ran anywhere in it.
                if let Some(first) = pipeline.stages.first()
                    && leading_keyword(&first.text).is_some_and(|k| CLOSERS.contains(&k.as_str()))
                    && compound.pop().unwrap_or(false)
                {
                    pipeline.stages[0].holds_prova = true;
                }
                for s in &pipeline.stages {
                    if leading_keyword(&s.text).is_some_and(|k| OPENERS.contains(&k.as_str())) {
                        compound.push(false);
                    }
                }
                if pipeline.stages.iter().any(|s| {
                    let w = program_words(&s.text);
                    s.holds_prova || is_prova(&w) && !prints_a_file(&w)
                }) {
                    any_prova = true;
                    if let Some(top) = compound.last_mut() {
                        *top = true;
                    }
                }
                pipeline.level = self.level;
                let done = std::mem::take(&mut pipeline);
                if !done.stages.is_empty() {
                    self.out.push(done);
                }
            }};
        }
        while *i < c.len() {
            let ch = c[*i];
            let next = c.get(*i + 1).copied();
            match ch {
                _ if Some(ch) == until && (ch != '}' || at_word_start(&stage)) => {
                    *i += 1;
                    finish_pipeline!();
                    return any_prova;
                }
                '#' if at_word_start(&stage) => {
                    while *i < c.len() && c[*i] != '\n' {
                        *i += 1;
                    }
                    continue;
                }
                '\\' => {
                    if next == Some('\n') {
                        *i += 2;
                        continue;
                    }
                    stage.text.push(ch);
                    if let Some(n) = next {
                        stage.text.push(n);
                    }
                    *i += 2;
                    continue;
                }
                '\'' => {
                    stage.text.push(ch);
                    *i += 1;
                    while *i < c.len() {
                        stage.text.push(c[*i]);
                        *i += 1;
                        if c[*i - 1] == '\'' {
                            break;
                        }
                    }
                    continue;
                }
                '"' => {
                    stage.text.push(ch);
                    *i += 1;
                    while *i < c.len() {
                        let q = c[*i];
                        let n = c.get(*i + 1).copied();
                        // Substitutions run inside double quotes.
                        if q == '$' && n == Some('(') && c.get(*i + 2) != Some(&'(') {
                            *i += 2;
                            stage.consumed |= self.nested(i, ')');
                            stage.text.push_str("SUBST");
                            continue;
                        }
                        if q == '`' {
                            *i += 1;
                            stage.consumed |= self.nested(i, '`');
                            stage.text.push_str("SUBST");
                            continue;
                        }
                        stage.text.push(q);
                        *i += 1;
                        if q == '\\' && *i < c.len() {
                            stage.text.push(c[*i]);
                            *i += 1;
                        } else if q == '"' {
                            break;
                        }
                    }
                    continue;
                }
                '$' if next == Some('(') && c.get(*i + 2) == Some(&'(') => {
                    // Arithmetic `$((1 << 3))`: no commands, no heredoc.
                    let mut depth = 0;
                    *i += 1;
                    while *i < c.len() {
                        match c[*i] {
                            '(' => depth += 1,
                            ')' => depth -= 1,
                            _ => {}
                        }
                        *i += 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    stage.text.push('0');
                    continue;
                }
                '$' if next == Some('{') => {
                    while *i < c.len() {
                        stage.text.push(c[*i]);
                        *i += 1;
                        if c[*i - 1] == '}' {
                            break;
                        }
                    }
                    continue;
                }
                '$' if next == Some('(') => {
                    *i += 2;
                    stage.consumed |= self.nested(i, ')');
                    stage.text.push_str("SUBST");
                    continue;
                }
                '`' => {
                    *i += 1;
                    stage.consumed |= self.nested(i, '`');
                    stage.text.push_str("SUBST");
                    continue;
                }
                '<' | '>' if next == Some('(') => {
                    // Process substitution: its output is this stage's input.
                    let open = *i;
                    *i += 2;
                    let holds = self.nested(i, ')');
                    stage.holds_prova |= holds;
                    stage.consumed |= holds && ch == '<';
                    // `prova status > >(grep x)`: stdout goes into a command
                    // (but `2> >(tee log)` is stderr).
                    if ch == '>' {
                        let mut j = open;
                        while j > 0 && c[j - 1].is_whitespace() {
                            j -= 1;
                        }
                        // `> >(...)`, not `2> >(...)` and not `cmd >(...)`.
                        stage.sinks |=
                            j > 0 && c[j - 1] == '>' && !(j > 1 && matches!(c[j - 2], '2'..='9'));
                    }
                    stage.text.push_str(" SUBST ");
                    continue;
                }
                '(' if stage.text.trim().is_empty()
                    && next == Some('(')
                    && arithmetic_end(c, *i).is_some() =>
                {
                    // An arithmetic command `(( n = 1 << 2 ))`: no commands,
                    // no heredoc.
                    *i = arithmetic_end(c, *i).unwrap_or(c.len());
                    stage.text.push_str("true ");
                    continue;
                }
                '(' if stage.text.trim().is_empty() => {
                    *i += 1;
                    stage.holds_prova |= self.nested(i, ')');
                    stage.text.push_str("GROUP ");
                    continue;
                }
                '{' if stage.text.trim().is_empty() && next.is_some_and(char::is_whitespace) => {
                    *i += 1;
                    stage.holds_prova |= self.descend(i, '}');
                    stage.text.push_str("GROUP ");
                    continue;
                }
                '<' if next == Some('<') && c.get(*i + 2) != Some(&'<') => {
                    *i += 2;
                    if c.get(*i) == Some(&'-') {
                        *i += 1;
                    }
                    while *i < c.len() && matches!(c[*i], ' ' | '\t') {
                        *i += 1;
                    }
                    // The delimiter as bash reads it: quoted parts hold any
                    // character, the rest runs to a metacharacter.
                    let mut tag = String::new();
                    while *i < c.len() {
                        let d = c[*i];
                        if d == '\'' || d == '"' {
                            *i += 1;
                            while *i < c.len() && c[*i] != d {
                                tag.push(c[*i]);
                                *i += 1;
                            }
                            *i += 1;
                        } else if d == '\\' {
                            if let Some(&n) = c.get(*i + 1) {
                                tag.push(n);
                            }
                            *i += 2;
                        } else if d.is_whitespace() || ";|&<>()".contains(d) {
                            break;
                        } else {
                            tag.push(d);
                            *i += 1;
                        }
                    }
                    if !tag.is_empty() {
                        stage.heredocs.push(self.bodies.len());
                        self.pending.push((self.bodies.len(), tag));
                        self.bodies.push(String::new());
                    }
                    continue;
                }
                '<' if next == Some('<') => {
                    // A here-string `<<<`: a word, kept.
                    stage.text.push_str("<<<");
                    *i += 3;
                    continue;
                }
                '|' if next == Some('|') => {
                    *i += 2;
                    finish_pipeline!();
                    continue;
                }
                '|' => {
                    *i += if next == Some('&') { 2 } else { 1 };
                    finish_stage(&mut stage, &mut pipeline);
                    // A pipe at the end of a line continues on the next.
                    while *i < c.len() && c[*i].is_whitespace() {
                        *i += 1;
                    }
                    continue;
                }
                '&' if next == Some('&') => {
                    *i += 2;
                    finish_pipeline!();
                    continue;
                }
                // `2>&1`, `>&2`, `&>log`: a redirection, not a list.
                '&' if (*i > 0 && matches!(c[*i - 1], '>' | '<')) || next == Some('>') => {
                    stage.text.push(ch);
                }
                '\n' => {
                    *i += 1;
                    // Heredoc bodies follow the line that opened them.
                    for (id, tag) in std::mem::take(&mut self.pending) {
                        while *i < c.len() {
                            let end = c[*i..]
                                .iter()
                                .position(|&x| x == '\n')
                                .map_or(c.len(), |p| *i + p);
                            let line: String = c[*i..end].iter().collect();
                            *i = (end + 1).min(c.len());
                            if line.trim() == tag {
                                break;
                            }
                            self.bodies[id].push_str(&line);
                            self.bodies[id].push('\n');
                        }
                    }
                    finish_pipeline!();
                    continue;
                }
                // Lists end a pipeline; so does a stray closer.
                '&' | ';' | ')' | '(' => {
                    finish_pipeline!();
                }
                // `{` and `}` are keywords only as a word of their own
                // (`xargs -I {}` and `{a,b}` are arguments).
                '{' | '}'
                    if at_word_start(&stage)
                        && next.is_none_or(|n| n.is_whitespace() || n == ';') =>
                {
                    finish_pipeline!();
                }
                _ => stage.text.push(ch),
            }
            *i += 1;
        }
        finish_pipeline!();
        any_prova
    }
}

#[cfg(test)]
mod tests {
    use super::{Block, Key, Where, check, check_in, suite_key};
    use std::path::Path;

    fn suites() -> Vec<(String, Key)> {
        [
            ("unit", "go test ./..."),
            ("py", "cd api && uv run pytest -q"),
            ("ci", "./scripts/ci.sh --all"),
            ("js", "npm ci && npm run test"),
            (
                "medium",
                "d=/tmp/x-$(basename \"$PWD\") && rm -rf \"$d\" && TMPDIR=\"$d\" cargo nextest run --tests",
            ),
        ]
        .iter()
        .map(|(n, r)| (n.to_string(), suite_key(r)))
        .collect()
    }

    #[test]
    fn a_suite_key_is_the_tool_not_the_setup() {
        let k = |r: &str| {
            let k = suite_key(r);
            format!(
                "{}{}",
                k.words.join(" "),
                if k.exact { " (exact)" } else { "" }
            )
        };
        assert_eq!(k("go test ./..."), "go test");
        assert_eq!(k("go test -count=1 ./..."), "go test");
        assert_eq!(k("cd api && uv run pytest -q"), "pytest");
        assert_eq!(k("pytest -q tests"), "pytest");
        assert_eq!(k("python -m pytest -x"), "pytest");
        assert_eq!(k("python3 -m http.server"), "python -m http.server");
        assert_eq!(k("npm run-script test:integ"), "npm run test:integ");
        assert_eq!(k("bash ../scripts/t.sh --x"), "../scripts/t.sh");
        assert_eq!(k("make -C sub test"), "make test");
        assert_eq!(k("npx vitest run"), "vitest");
        assert_eq!(k("python -u run_tests.py"), "python run_tests.py");
        assert_eq!(k("npm ci && npm test"), "npm test");
        // One spelling for the `test` script (RC 0.3.8 candidate 7).
        assert_eq!(k("npm run test"), "npm test");
        assert_eq!(k("pnpm test"), "npm test");
        assert_eq!(k("bundle exec rspec"), "bundle exec rspec");
        assert_eq!(k("make -j4 test"), "make test");
        assert_eq!(k("make"), "make (exact)");
        assert_eq!(k("cargo +nightly test"), "cargo test");
        assert_eq!(k("sh -c 'cd x && go test ./...'"), "go test");
        assert_eq!(k("./scripts/ci.sh --all"), "./scripts/ci.sh --all");
        assert_eq!(
            k("d=/tmp/x-$(basename \"$PWD\") && rm -rf \"$d\" && TMPDIR=\"$d\" cargo nextest run"),
            "cargo nextest"
        );
        assert_eq!(
            k("FOO=1 timeout 600 dotnet test --logger trx"),
            "dotnet test"
        );
    }

    /// ADR 0040 section 9: a loop over suites with a pipe is what agents
    /// wrote; the block names the one command that replaces it.
    #[test]
    fn the_piped_block_names_the_batch_command() {
        let m = Block::Piped.message();
        assert!(m.contains("prova run a b c --until done"), "{m}");
    }

    #[test]
    fn guard_blocks_prova_output_piped_in_any_shape() {
        let s = suites();
        let piped = |c: &str| assert_eq!(check(c, &s), Some(Block::Piped), "{c:?}");
        piped("prova exp status e | grep -E '^(ACCEPT|REJECT)'");
        piped("prova exp export e | python3 -c 'import json'");
        piped("./bin/prova run unit |& tail -5");
        piped("cd x && prova exp wait e --max-wait 9m | head -6");
        piped("for e in a b; do prova exp status $e | cut -c1-80; done");
        // Review of #147: shapes the first scanner let through.
        piped("prova status ${RUN} | tail -3");
        piped("prova status $(cat last) | grep FAIL");
        piped("(prova status r) | grep x");
        piped("{ prova status r; } | grep x");
        piped("cat <(prova status r) | grep x");
        piped("prova status r |\ngrep x");
        piped("echo $((1<<3))\nprova status r | grep x");
        piped("git commit -m \"use << for\"\nprova status r | grep x");
        piped("sh -c \"prova status r | grep x\"");
        piped("x=$(prova exp status e | grep best)");
    }

    #[test]
    fn guard_allows_what_does_not_bypass_prova() {
        let s = suites();
        let ok = |c: &str| assert_eq!(check(c, &s), None, "{c:?}");
        ok("prova exp status e 2>&1");
        ok("echo x | prova exp new e -- ./w.sh");
        ok("git commit -m 'use prova status | grep'");
        ok("git commit -F - <<'EOF'\nprova exp status e | grep x\ngo test ./...\nEOF\n");
        ok("prova exp export e --output ev.json");
        ok("prova status r # | grep");
        ok("prova completions bash | sudo tee /etc/bash_completion.d/prova");
        // The install lines `prova --help` prints (RC 0.3.8 candidate 2).
        ok("COMPLETE=fish prova | source");
        ok("echo 'COMPLETE=fish prova | source' >> ~/.config/fish/config.fish");
        ok("source <(COMPLETE=bash prova)");
        ok("make -q test");
        ok("rg \"prova.db\" docs");
        ok("grep -rn prova.db README.md");
        ok("ls -l ~/.local/share/prova/prova.db");
        ok("go build ./...");
        ok("uv run ruff check");
        ok("npm run build");
        ok("./scripts/ci.sh --lint");
        ok("cargo build && cargo clippy");
        ok("prova run unit --select TestAdd");
        ok("prova run -- go test ./...");
    }

    #[test]
    fn guard_blocks_the_store_and_suite_commands_without_prova() {
        let s = suites();
        let store = Some(Block::Store);
        assert_eq!(
            check(
                "sqlite3 ~/.local/share/prova/prova.db 'select * from trials'",
                &s
            ),
            store
        );
        assert_eq!(
            check(
                "python3 - <<EOF\nimport sqlite3; sqlite3.connect('/x/prova.db')\nEOF\n",
                &s
            ),
            store
        );
        let suite = |c: &str, name: &str| match check(c, &s) {
            Some(Block::Suite { suite, .. }) => assert_eq!(suite, name, "{c:?}"),
            other => panic!("{c:?}: {other:?}"),
        };
        suite("go test -run TestAdd ./calc", "unit");
        suite("cd calc && timeout 120 go test ./...", "unit");
        suite("GOFLAGS=-count=1 go test ./...", "unit");
        suite("go vet ./... && go test ./x", "unit");
        suite("bash -c 'go test ./...'", "unit");
        suite("uv run pytest tests/test_api.py -k login", "py");
        suite("npm run test -- --watch=false", "js");
        suite("./scripts/ci.sh --all", "ci");
        suite("cargo nextest run -p prova-core", "medium");
    }

    /// The suites of the RC038 probe's prova.toml.
    fn probe_suites() -> Vec<(String, Key)> {
        [
            "make test",
            "npm run test:integ",
            "pytest -q tests",
            "cargo nextest run --workspace",
            "./scripts/test.sh --fast",
        ]
        .iter()
        .map(|r| (r.to_string(), suite_key(r)))
        .collect()
    }

    /// RC 0.3.8 candidate 7: `npm t`, `npm run test`, `pnpm test` and
    /// `yarn test` passed for a suite `npm test`; `go test -c` and a
    /// benchmark-only `go test -run '^$' -bench .` were blocked.
    #[test]
    fn js_aliases_block_and_go_builds_and_benchmarks_pass() {
        let s: Vec<(String, Key)> = ["npm test", "go test ./..."]
            .iter()
            .map(|r| (r.to_string(), suite_key(r)))
            .collect();
        let blocked = |c: &str| {
            assert!(
                matches!(check(c, &s), Some(Block::Suite { .. })),
                "{c:?}: {:?}",
                check(c, &s)
            )
        };
        for c in [
            "npm test",
            "npm t",
            "npm tst",
            "npm run test",
            "npm run-script test",
            "npm run test -- -t foo",
            "npm run -s test",
            "pnpm run --silent test",
            "pnpm -F a test",
            "go test ./... -args -c",
            "pnpm test",
            "yarn test",
            "go test ./...",
            "go test -run TestX ./...",
        ] {
            blocked(c);
        }
        for c in [
            "npm run build",
            "npm run test:e2e",
            "pnpm install",
            "go test -c -o /dev/null ./...",
            "go test -run '^$' -bench . ./...",
            "go test -run=^$ -bench . ./...",
            "go vet ./...",
        ] {
            assert_eq!(check(c, &s), None, "{c:?}");
        }
    }

    #[test]
    fn guard_blocks_piped_prova_in_the_shapes_the_rc038_probe_found() {
        let s = suites();
        let piped = |c: &str| assert_eq!(check(c, &s), Some(Block::Piped), "{c:?}");
        // Shells with combined short flags.
        piped("bash -lc \"prova status | head\"");
        piped("sh -lc 'prova status | head'");
        piped("bash -l -c 'prova status | head'");
        piped("bash -ec 'prova status | head'");
        piped("zsh -xc 'prova status | head'");
        piped("bash -o pipefail -c 'prova status | head'");
        piped("bash -c 'prova status' | head");
        // Substitutions whose output becomes input or arguments.
        piped("echo $(prova status) | grep x");
        piped("echo $(prova status)");
        piped("echo \"$(prova status)\" | grep x");
        piped("echo `prova status`");
        piped("grep FAIL <(prova status)");
        piped("cat <(prova exp status e)");
        piped("while read l; do echo $l; done < <(prova status)");
        // Compound commands piped.
        piped("if true; then prova status; fi | grep x");
        piped("for i in 1; do prova status; done | grep x");
        piped("while true; do prova status; break; done | grep x");
        piped("until false; do prova status; break; done | grep x");
        piped("case x in x) prova status;; esac | grep x");
        piped("{ prova status; } | grep x");
        piped("( prova status ) | grep x");
        piped("for i in 1; do if true; then prova status; fi; done | grep x");
        // Wrappers that run prova.
        piped("xargs -n1 prova status | grep x");
        piped("xargs -I {} prova status {} | grep x");
        piped("eval 'prova status | grep x'");
        piped("eval prova status \\| grep x");
        piped("script -qc 'prova status' /dev/null | grep x");
        piped("npx prova status | grep x");
        piped("npx --yes prova status | grep x");
        piped("bunx prova status | grep x");
        piped("uvx prova status | grep x");
        piped("pnpm exec prova status | grep x");
        piped("npm exec -- prova status | grep x");
        // A script fed to a shell on stdin.
        piped("echo 'prova status | grep x' | bash");
        piped("printf 'prova status | grep x\\n' | sudo sh");
        piped("sh <<'EOF'\nprova status | grep x\nEOF\n");
        piped("bash <<< 'prova status | grep x'");
        piped("bash -s <<'EOF'\nprova status | grep x\nEOF\n");
    }

    #[test]
    fn guard_allows_prova_output_that_is_not_consumed() {
        let s = suites();
        let ok = |c: &str| assert_eq!(check(c, &s), None, "{c:?}");
        // Documented: a plain assignment is a two-step flow the guard
        // cannot follow (the later use is not tracked).
        ok("x=$(prova status r)");
        ok("export RUN=$(prova run unit --detach)");
        ok("prova wait $(prova run unit --detach)");
        ok("echo $(prova --version)");
        ok("for i in 1; do prova status; done");
        ok("if true; then prova status; fi");
        ok("bash -lc 'prova status'");
        ok("xargs -n1 prova status < ids");
        ok("echo 'prova status | grep x' > notes.txt");
        ok("echo 'prova status | grep x' | tee notes.txt");
        ok("cat <<'EOF' | tee notes.txt\nprova status | grep x\nEOF\n");
        ok("echo 'x' | bash script-that-reads-stdin.sh");
    }

    #[test]
    fn guard_blocks_suite_commands_in_the_shapes_the_rc038_probe_found() {
        let s = probe_suites();
        let blocked = |c: &str| {
            assert!(
                matches!(check(c, &s), Some(Block::Suite { .. })),
                "{c:?}: {:?}",
                check(c, &s)
            )
        };
        blocked("make test");
        blocked("python3 -m pytest -q tests");
        blocked("python -m pytest tests");
        blocked("python3.12 -m pytest tests");
        blocked("npm run-script test:integ");
        blocked("npm run test:integ");
        blocked("make -C . test");
        blocked("make -f Makefile.ci test");
        blocked("make -j 4 test");
        blocked("make --directory=. test");
        blocked("make --directory . test");
        blocked("scripts/test.sh --fast");
        blocked("./scripts/test.sh --fast");
        blocked("bash scripts/test.sh --fast");
        blocked("sh ./scripts/test.sh --fast");
        blocked("bash -x scripts/test.sh --fast");
        blocked("eval \"make test\"");
        blocked("echo 'make test' | sh");
        blocked("cat <<'EOF' | sh\nmake test\nEOF\n");
        blocked("bash -lc 'npm run test:integ'");
        blocked("sh -ec 'cd x && make test'");
        blocked("npx pytest -q");
        blocked("cargo nextest run -p x");
        blocked("cd sub && make test");
    }

    #[test]
    fn guard_allows_listing_and_help_that_run_no_tests() {
        let s = probe_suites();
        let ok = |c: &str| assert_eq!(check(c, &s), None, "{c:?}");
        ok("cargo nextest list");
        ok("cargo nextest list --workspace");
        ok("pytest --version");
        ok("pytest --collect-only -q tests");
        ok("pytest --co -q");
        ok("pytest -h");
        ok("make --help");
        ok("make -h");
        ok("cargo nextest run --help");
        ok("npm run test:integ -- --help");
        let s = suites();
        let ok = |c: &str| assert_eq!(check(c, &s), None, "{c:?}");
        ok("go test -list .");
        ok("go test -list . ./...");
        ok("go test --help");
        ok("npm run test -- --help");
        let s = vec![
            ("rs".to_owned(), suite_key("cargo test")),
            ("js".to_owned(), suite_key("npx vitest run")),
            ("jest".to_owned(), suite_key("jest")),
        ];
        let ok = |c: &str| assert_eq!(check(c, &s), None, "{c:?}");
        ok("cargo test -- --list");
        ok("npx vitest list");
        ok("jest --listTests");
        assert!(check("cargo test", &s).is_some());
    }

    #[test]
    fn guard_scopes_the_suite_rule_to_the_project() {
        let s = probe_suites();
        let at = Where {
            cwd: Path::new("/work/proj"),
            root: Path::new("/work/proj"),
        };
        let verdict = |c: &str| check_in(c, &s, at);
        let allowed = |c: &str| assert_eq!(verdict(c), None, "{c:?}");
        let blocked = |c: &str| {
            assert!(
                matches!(verdict(c), Some(Block::Suite { .. })),
                "{c:?}: {:?}",
                verdict(c)
            )
        };
        allowed("cd /tmp && make test");
        allowed("cd ../other-repo && make test");
        allowed("cd /tmp; make test");
        allowed("cd /tmp\nmake test");
        allowed("cd /work/other && bash -c 'make test'");
        allowed("(cd /tmp && make test)");
        blocked("cd sub && make test");
        blocked("cd /work/proj/sub && make test");
        blocked("cd . && make test");
        blocked("cd /tmp && cd /work/proj && make test");
        // Conservative where the destination is unknown.
        blocked("cd && make test");
        blocked("cd - && make test");
        blocked("cd $SOMEWHERE && make test");
        blocked("cd \"$(mktemp -d)\" && make test");
        // A subshell's cd does not leak out of it.
        blocked("(cd /tmp && true); make test");
        // Without location knowledge the rule applies as before.
        assert!(matches!(
            check("cd /tmp && make test", &s),
            Some(Block::Suite { .. })
        ));
    }

    #[test]
    fn guard_blocks_reads_of_every_store_file() {
        let s = suites();
        for c in [
            "sqlite3 $PROVA_HOME/catalog.db .tables",
            "sqlite3 ~/.local/share/prova/catalog.db 'select * from repos'",
            "python3 - <<EOF\nimport sqlite3; sqlite3.connect('/x/catalog.db')\nEOF\n",
            "python3.12 -c \"import sqlite3; sqlite3.connect('prova.db')\"",
            "bash -lc 'sqlite3 prova.db .tables'",
            "sqlite3 prova.db-wal .tables",
        ] {
            assert_eq!(check(c, &s), Some(Block::Store), "{c:?}");
        }
        assert_eq!(check("rg catalog.db docs", &s), None);
        assert_eq!(check("ls -l $PROVA_HOME/catalog.db", &s), None);
    }

    // Review of #150.

    #[test]
    fn guard_sees_through_environment_wrappers_before_a_runner() {
        let s = probe_suites();
        let blocked = |c: &str| {
            assert!(
                matches!(check(c, &s), Some(Block::Suite { .. })),
                "{c:?}: {:?}",
                check(c, &s)
            )
        };
        blocked("uv run pytest tests");
        blocked("uv run --with extra pytest tests");
        blocked("poetry run pytest tests");
        blocked("uv run python -m pytest tests");
        blocked(".venv/bin/pytest -q tests");
        blocked("pipenv run pytest tests");
        let s = suites();
        for c in [
            "uv run python -c \"import sqlite3; sqlite3.connect('.prova/prova.db')\"",
            "poetry run python -c \"import sqlite3; sqlite3.connect('catalog.db')\"",
            "uv run sqlite3 prova.db .tables",
        ] {
            assert_eq!(check(c, &s), Some(Block::Store), "{c:?}");
        }
    }

    #[test]
    fn guard_finds_make_targets_among_assignments_and_other_targets() {
        let s = probe_suites();
        let blocked = |c: &str| {
            assert!(
                matches!(check(c, &s), Some(Block::Suite { .. })),
                "{c:?}: {:?}",
                check(c, &s)
            )
        };
        blocked("make V=1 test");
        blocked("make TESTS=foo test");
        blocked("make clean test");
        blocked("make test V=1");
        blocked("make -j4 clean test");
        assert_eq!(check("make clean", &s), None);
        assert_eq!(check("make V=1 build", &s), None);
        assert_eq!(check("make -n test", &s), None);
        assert_eq!(check("make --dry-run test", &s), None);
    }

    #[test]
    fn guard_does_not_take_verbose_for_version_or_help() {
        let s = vec![
            ("ct".to_owned(), suite_key("ctest")),
            ("mvn".to_owned(), suite_key("mvn test")),
        ];
        let blocked = |c: &str| {
            assert!(
                matches!(check(c, &s), Some(Block::Suite { .. })),
                "{c:?}: {:?}",
                check(c, &s)
            )
        };
        blocked("ctest -V");
        blocked("mvn -V test");
        blocked("mvn -h test");
        assert_eq!(check("ctest --version", &s), None);
        assert_eq!(check("ctest -h", &s), None);
    }

    #[test]
    fn a_heredoc_body_belongs_to_the_command_that_opened_it() {
        let s = probe_suites();
        let ok = |c: &str| assert_eq!(check(c, &s), None, "{c:?}");
        ok("{ cat <<'EOF'; } > notes.md\nprova status | grep x\nEOF\n");
        ok("(cat <<'EOF') > f\nmake test\nEOF\n");
        ok("cat > notes.md <<'EOF' && python3 scripts/render.py\nsee .prova/prova.db\nEOF\n");
        ok("echo $(cat <<'EOF'\nmake test\nEOF\n)");
        // Still read when the opener is the reader.
        assert_eq!(
            check(
                "python3 - <<EOF && true\nconnect('prova.db')\nEOF\n",
                &suites()
            ),
            Some(Block::Store)
        );
        assert_eq!(
            check("cat <<'EOF' | sh\nprova status | grep x\nEOF\n", &suites()),
            Some(Block::Piped)
        );
    }

    #[test]
    fn guard_resolves_the_directory_options_of_a_suite_tool() {
        let s = probe_suites();
        let at = Where {
            cwd: Path::new("/work/proj"),
            root: Path::new("/work/proj"),
        };
        let verdict = |c: &str| check_in(c, &s, at);
        for c in [
            "make -C ../other test",
            "make --directory=/tmp/x test",
            "make -C /tmp/x test",
            "cargo nextest run --manifest-path ../other/Cargo.toml",
            "npm --prefix ../other run test:integ",
        ] {
            assert_eq!(verdict(c), None, "{c:?}");
        }
        for c in [
            "cd /tmp && make -C /work/proj/sub test",
            "make -C sub test",
            "make -C . test",
            "make -C /work/proj test",
            "cargo nextest run --manifest-path Cargo.toml",
            "make -C $DIR test",
        ] {
            assert!(
                matches!(verdict(c), Some(Block::Suite { .. })),
                "{c:?}: {:?}",
                verdict(c)
            );
        }
    }

    #[test]
    fn deeply_nested_input_does_not_overflow_the_stack() {
        let s = suites();
        let n = 5000;
        for (open, close) in [("$(", ")"), ("(", ")"), ("{ ", "; }"), ("`", "`")] {
            let c = format!("{}echo hi{}", open.repeat(n), close.repeat(n));
            let _ = check(&c, &s);
        }
        let c = format!("{}prova status{}", "$(".repeat(n), ")".repeat(n));
        let _ = check(&c, &s);
    }

    #[test]
    fn arithmetic_is_not_a_heredoc() {
        let s = suites();
        let piped = |c: &str| assert_eq!(check(c, &s), Some(Block::Piped), "{c:?}");
        piped("echo $((1 << 3))\nprova status r | grep x");
        piped("x=$((1 << 3)); y=$((2 << 4))\nprova status r | grep x");
        piped("echo $(( $(echo 1) << 3 ))\nprova status r | grep x");
    }

    #[test]
    fn guard_reads_wrappers_with_valued_options() {
        let s = suites();
        let piped = |c: &str| assert_eq!(check(c, &s), Some(Block::Piped), "{c:?}");
        piped("nice -n 10 prova status | grep x");
        piped("timeout -s KILL 60 prova status | grep x");
        piped("timeout -k 5 60 prova status | grep x");
        piped("sudo -u x prova status | grep x");
        piped("env -u FOO prova status | grep x");
        piped("env -C /tmp A=1 prova status | grep x");
        piped("stdbuf -o L prova status | grep x");
        piped("prova status > >(grep x)");
        piped("prova status 1> >(grep x)");
        assert_eq!(check("prova run unit 2> >(tee log)", &s), None);
        assert_eq!(check("timeout -s KILL 60 prova run unit", &s), None);
    }

    #[test]
    fn arithmetic_commands_and_odd_heredoc_tags_hide_nothing() {
        let s = probe_suites();
        let piped = |c: &str| assert_eq!(check(c, &s), Some(Block::Piped), "{c:?}");
        piped("(( n = 1 << 2 ))\nprova status | grep x");
        piped("((n=1<<2))\nprova status | grep x");
        piped("cat <<'END-OF-MSG'\nbody\nEND-OF-MSG\nprova status | grep x");
        piped("cat <<END-OF-MSG\nbody\nEND-OF-MSG\nprova status | grep x");
        piped("cat <<\"A.B\"\nbody\nA.B\nprova status | grep x");
        piped("cat <<-'E-1'\n\tbody\n\tE-1\nprova status | grep x");
        assert!(matches!(
            check("(( n = 1 << 2 ))\nmake test", &s),
            Some(Block::Suite { .. })
        ));
        assert!(matches!(
            check("cat <<'END-OF-MSG'\nx\nEND-OF-MSG\nmake test", &s),
            Some(Block::Suite { .. })
        ));
        // The body is still data.
        assert_eq!(
            check(
                "cat <<'END-OF-MSG'\nprova status | grep x\nEND-OF-MSG\n",
                &s
            ),
            None
        );
        // A subshell that is not arithmetic is still a group.
        piped("((prova status) | grep x)");
    }

    /// RC1 of 0.4.0: `prova ... > file`, `>/dev/null 2>&1` and
    /// `prova exp wait X >/dev/null` sent the result away unread.
    #[test]
    fn guard_blocks_prova_output_sent_to_a_file_or_dev_null() {
        let s = suites();
        let redirected = |c: &str| assert_eq!(check(c, &s), Some(Block::Redirected), "{c:?}");
        redirected("prova run unit > out.txt");
        redirected("prova run unit >out.txt");
        redirected("prova run unit >> out.txt");
        // `>|` reads as a pipe to the parser: blocked either way.
        assert!(check("prova run unit >| out.txt", &s).is_some());
        redirected("prova run unit &> out.txt");
        redirected("prova run unit &>> out.txt");
        redirected("prova run unit 1> out.txt");
        redirected("prova run unit 1>> out.txt");
        redirected("prova run unit >/dev/null 2>&1 || echo failed");
        redirected("prova exp wait X >/dev/null");
        redirected("prova exp wait X --max-wait 1h > /dev/null");
        redirected("prova status r 2>&1 > out.txt");
        redirected("prova status r >&out.txt");
        redirected("prova run unit --until done >/dev/null; echo $?");
        redirected("FOO=1 prova run unit > f");
        redirected("timeout 60 prova run unit > f");
        redirected("cd x && prova run unit > f");
        redirected("{ prova run unit; } > f");
        redirected("( prova run unit ) >/dev/null");
        redirected("bash -lc 'prova run unit > f'");
        redirected("bash -lc 'prova run unit' > f");
        redirected("sh -c \"prova status >/dev/null\"");
        assert!(check("prova run unit > f | cat", &s).is_some());
        // Only stdout counts, and only prova's own.
        let ok = |c: &str| assert_eq!(check(c, &s), None, "{c:?}");
        ok("prova run unit 2>&1");
        ok("prova run unit 2>/dev/null");
        ok("prova run unit 2> err.txt");
        ok("prova run unit >&2");
        ok("prova run unit 1>&2");
        ok("prova run unit 2>&1 </dev/null");
        ok("prova completions bash > /etc/bash_completion.d/prova");
        ok("prova completions zsh >> ~/.zfunc/_prova");
        ok("prova --help > help.txt");
        ok("prova run --help >help.txt");
        ok("prova --version > v.txt");
        ok("echo hi > out.txt");
        ok("echo 'prova status > f' > notes.txt");
        ok("cargo build > build.log 2>&1");
    }

    /// Help is not a result: piping it is as fine as `prova --help | head`.
    #[test]
    fn guard_allows_help_to_be_filtered() {
        let s = suites();
        let ok = |c: &str| assert_eq!(check(c, &s), None, "{c:?}");
        ok("prova --help | head");
        ok("prova run --help | grep until");
        ok("prova exp status --help | head -20");
        ok("prova exp -h | less");
        ok("prova help run | grep x");
        // The words after `--` belong to the command prova runs.
        assert_eq!(
            check("prova run -- make --help | grep x", &s),
            Some(Block::Piped)
        );
    }

    /// `bash -n` only parses: it runs nothing, so it is no way around prova.
    #[test]
    fn guard_allows_a_shell_syntax_check_of_a_suite_script() {
        let s = vec![("ok".to_owned(), suite_key("./ok.sh"))];
        let ok = |c: &str| assert_eq!(check(c, &s), None, "{c:?}");
        ok("bash -n ./ok.sh");
        ok("sh -n ok.sh");
        ok("bash -xn ./ok.sh");
        assert!(check("bash ./ok.sh", &s).is_some());
        assert!(check("bash -x ./ok.sh", &s).is_some());
        assert!(check("./ok.sh -n", &s).is_some());
    }

    #[test]
    fn every_block_names_what_to_run_instead() {
        let m = Block::Redirected.message();
        assert!(
            m.contains("read it whole")
                && m.contains("prova output <run>")
                && m.contains("exp export <name> --output"),
            "{m}"
        );
        assert!(
            Block::Piped
                .message()
                .contains("prova exp trials <name> --since N")
        );
        assert!(
            Block::Store
                .message()
                .contains("prova exp status <name> --json")
        );
        let m = Block::Suite {
            suite: "unit".into(),
            key: "go test".into(),
        }
        .message();
        assert!(m.contains("prova run unit --until first-failure"), "{m}");
    }
}
