//! `prova.toml` (optional, ADR 0013) and the run specification derived from
//! it or from a bare command.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ids::{parse_duration, sha256_hex};

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("prova does not read {0}: rename it to prova.toml")]
    OldName(PathBuf),
    #[error("reading {0}: {1}")]
    Read(PathBuf, std::io::Error),
    #[error("{0}: {1}")]
    Parse(PathBuf, toml::de::Error),
    #[error("suite {suite}: invalid duration {value:?} for {field}")]
    Duration {
        suite: String,
        field: &'static str,
        value: String,
    },
    #[error(
        "suite {suite}: `{key}` was removed by ADR 0041: the command's exit code is the verdict, so no output pattern decides it. Delete `{key}`; if the command hides a failing exit (a pipe, `|| true`), call the test runner directly (`prova adopt` proposes it)"
    )]
    RemovedKey { suite: String, key: &'static str },
    #[error("no suite named {0:?} in prova.toml (known: {1})")]
    UnknownSuite(String, String),
    #[error("suite {0} has no `select` template; cannot run a single test{1}")]
    NoSelect(String, String),
    #[error(
        "invalid selection {0:?}: must be non-empty, not start with '-', no control characters"
    )]
    BadSelection(String),
}

impl ConfigError {
    /// The user's mistake in prova.toml or on the command line (exit 2),
    /// rather than a failure to read the file (exit 4).
    pub fn is_usage(&self) -> bool {
        !matches!(self, ConfigError::Read(..))
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Size {
    Small,
    Medium,
    Large,
}

impl Size {
    pub fn as_str(self) -> &'static str {
        match self {
            Size::Small => "small",
            Size::Medium => "medium",
            Size::Large => "large",
        }
    }

    pub fn parse(s: &str) -> Option<Size> {
        match s {
            "small" => Some(Size::Small),
            "medium" => Some(Size::Medium),
            "large" => Some(Size::Large),
            _ => None,
        }
    }

    /// Default idle budget before a stall is reported for a whole run.
    pub fn stall_after(self) -> Duration {
        match self {
            Size::Small => Duration::from_secs(20),
            Size::Medium => Duration::from_secs(60),
            Size::Large => Duration::from_secs(300),
        }
    }
    /// Per-test slow budget used until history exists (ADR 0005).
    pub fn slow_budget(self) -> Duration {
        match self {
            Size::Small => Duration::from_secs(1),
            Size::Medium => Duration::from_secs(30),
            Size::Large => Duration::from_secs(300),
        }
    }
    /// Per-test hard ceiling (ADR 0005, Bazel mapping).
    pub fn ceiling(self) -> Duration {
        match self {
            Size::Small => Duration::from_secs(60),
            Size::Medium => Duration::from_secs(300),
            Size::Large => Duration::from_secs(900),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Extra environment variable names to record (values are stored).
    #[serde(default)]
    pub env: Vec<String>,
    #[serde(default)]
    pub suite: BTreeMap<String, SuiteConfig>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuiteConfig {
    /// Shell command, run from the workspace root.
    pub run: String,
    /// Template running a subset: `{filter}` is replaced by the selection.
    pub select: Option<String>,
    pub size: Option<Size>,
    pub stall_after: Option<String>,
    pub kill_after: Option<String>,
    /// How long a run may wait on a file lock held by another process before
    /// it is killed (ADR 0040 section 2); four times `kill_after` by default.
    pub lock_wait_max: Option<String>,
    /// Extra result file globs, relative to the workspace root.
    #[serde(default)]
    pub results: Vec<String>,
    /// Framework stream adapter, e.g. `go-json` (level 3).
    pub adapter: Option<String>,
    /// Opt-in environment injection recipes (ADR 0013 section 6), e.g.
    /// `["pytest-junit"]`. Off unless listed; recorded with every run.
    #[serde(default)]
    pub inject: Vec<String>,
    /// `false` for a command that legitimately runs no tests (a lint step):
    /// "no test ran" is then neither a failure nor a warning (ADR 0017).
    pub expect_tests: Option<bool>,
}

/// How to start the process under test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CommandSpec {
    /// Executed directly, no shell.
    Argv(Vec<String>),
    /// Executed with `sh -c`; comes from `prova.toml`, owned by the project.
    Shell(String),
}

impl CommandSpec {
    /// The command as one line: an argv joined by spaces, unquoted, or the
    /// shell line as written. For matching text (filter syntax such as
    /// `-run=`); word boundaries are lost, so code that reads the command's
    /// words uses `words()`. `display` is for printing.
    pub fn raw(&self) -> String {
        match self {
            CommandSpec::Argv(a) => a.join(" "),
            CommandSpec::Shell(s) => s.clone(),
        }
    }

    /// The command's words, boundaries kept: the argv as given, or a shell
    /// line cut as the shell cuts it. Code that reads the command (container
    /// clients, the program) parses these, never `raw()`.
    pub fn words(&self) -> Vec<String> {
        match self {
            CommandSpec::Argv(a) => a.clone(),
            CommandSpec::Shell(s) => shell_words(s),
        }
    }

    /// The program the command runs: the first argv word, whole (a path
    /// may hold a space), or the first word of a shell line that is not a
    /// variable assignment (`FOO="a b" make test` runs `make`).
    pub fn program(&self) -> String {
        match self {
            CommandSpec::Argv(a) => a.first().cloned().unwrap_or_default(),
            CommandSpec::Shell(s) => shell_words(s)
                .into_iter()
                .find(|w| !is_assignment(w))
                .unwrap_or_default(),
        }
    }

    pub fn display(&self) -> String {
        match self {
            // Quoted as a shell would need it, so the line can be pasted
            // back (round 18).
            CommandSpec::Argv(a) => a
                .iter()
                .map(|w| {
                    let plain = !w.is_empty()
                        && w.chars()
                            .all(|c| c.is_ascii_alphanumeric() || "_./=:,@%+-".contains(c));
                    if plain {
                        w.clone()
                    } else {
                        shell_single_quote(w)
                    }
                })
                .collect::<Vec<_>>()
                .join(" "),
            CommandSpec::Shell(s) => s.clone(),
        }
    }
}

/// Immutable inputs of a run, stored as JSON with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RunSpec {
    pub command: CommandSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<String>,
    pub stall_after_ms: u64,
    pub kill_after_ms: u64,
    /// The ceiling of a lock wait; `None`: four times `kill_after_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_wait_max_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inject: Vec<String>,
    /// Keep the whole output, compressed, not only the excerpt (ADR 0016).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_output: bool,
    /// `Some(false)`: no test is expected (ADR 0017).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_tests: Option<bool>,
}

impl RunSpec {
    /// Whether "no test ran" is suspicious for this run.
    pub fn expects_tests(&self) -> bool {
        self.expect_tests != Some(false)
    }
}

/// A quiet run of a suite with no declared size stalls after this long, as
/// a small one does: inside the first `--until first-failure` wait (30 s),
/// so a hang is named on the first call (rounds 14 and 15).
pub const DEFAULT_STALL_AFTER: Duration = Duration::from_secs(20);
/// A test with no history in a suite with no declared size is called slow
/// after this long, inside the first 30 s wait (round 15: 60 s).
pub const DEFAULT_SLOW: Duration = Duration::from_secs(20);
pub const DEFAULT_KILL_AFTER: Duration = Duration::from_secs(3600);

/// Whether an injection recipe can act on `command`: the recipes that
/// configure one tool need that tool (or a wrapper that may run it: make,
/// npm, a script) in the command.
fn recipe_applies(recipe: &str, command: &str) -> bool {
    let runs = |tool: &str| command.contains(tool);
    let indirect = ["make", "npm", "yarn", "pnpm", "./", "sh ", "bash "]
        .iter()
        .any(|w| command.contains(w));
    match recipe {
        "gotestsum-json" => runs("gotestsum") || (indirect && !runs("go test")),
        "vitest-stream" => runs("PROVA_VITEST_REPORTER"),
        _ => true,
    }
}

/// Workspace root: nearest ancestor with `prova.toml`, else with `.git`,
/// else `start` itself.
pub fn find_root(start: &Path) -> PathBuf {
    for marker in ["prova.toml", ".git"] {
        if let Some(dir) = start.ancestors().find(|d| d.join(marker).exists()) {
            return dir.to_path_buf();
        }
    }
    start.to_path_buf()
}

pub fn load(root: &Path) -> Result<Config, ConfigError> {
    let path = root.join("prova.toml");
    if !path.exists() {
        return Ok(Config::default());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| ConfigError::Read(path.clone(), e))?;
    // The keys ADR 0041 removed are looked for in the raw table first, so the
    // error names the key (and the struct's own "expected one of" never
    // lists them).
    let table: toml::Table =
        toml::from_str(&text).map_err(|e| ConfigError::Parse(path.clone(), e))?;
    check_removed_keys(&table)?;
    toml::from_str(&text).map_err(|e| ConfigError::Parse(path, e))
}

/// The suites' commands of `prova.toml`, read without validating it, for
/// `prova guard`: a config prova would refuse (an unknown key, a removed
/// `pass`, a bad duration, even broken TOML) must not turn the guard off, or
/// the one file that names the suites would be the way around it. A table
/// that parses gives each `[suite.NAME]`'s `run`; text that does not is
/// scanned line by line for the same two things. The second value is a
/// one-line warning when the text did not parse (with the error's line),
/// for the guard to print so the agent sees why (#176).
pub fn suite_commands_unchecked(root: &Path) -> (Vec<(String, String)>, Option<String>) {
    let Ok(text) = std::fs::read_to_string(root.join("prova.toml")) else {
        return (Vec::new(), None);
    };
    let err = match text.parse::<toml::Table>() {
        Ok(table) => {
            let suites = table
                .get("suite")
                .and_then(toml::Value::as_table)
                .map(|suites| {
                    suites
                        .iter()
                        .filter_map(|(name, v)| {
                            let run = v.get("run")?.as_str()?;
                            Some((name.clone(), run.to_owned()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            return (suites, None);
        }
        Err(e) => e,
    };
    let at = err
        .span()
        .map(|r| text[..r.start.min(text.len())].matches('\n').count() + 1);
    let warning = format!(
        "prova guard: prova.toml does not parse{}: {}; suite commands are read from its lines, which may miss some",
        at.map(|l| format!(" (line {l})")).unwrap_or_default(),
        err.message().lines().next().unwrap_or("invalid TOML")
    );
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some(name) = t.strip_prefix("[suite.").and_then(|r| r.strip_suffix(']')) {
            current = Some(name.trim_matches('"').to_owned());
        } else if t.starts_with('[') {
            current = None;
        } else if let (Some(name), Some(rest)) = (&current, t.strip_prefix("run")) {
            let rest = rest.trim_start();
            if let Some(value) = rest.strip_prefix('=') {
                let v = value.trim();
                let v = v
                    .strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')));
                if let Some(v) = v {
                    out.push((name.clone(), v.replace("\\\"", "\"")));
                }
            }
        }
    }
    (out, Some(warning))
}

/// Implicit suite name for a bare command (ADR 0013): same command in the
/// same directory is the same suite.
pub fn implicit_suite(argv: &[String], rel_cwd: &str) -> String {
    let key = format!("{rel_cwd}\0{}", argv.join("\0"));
    format!("cmd:{}", &sha256_hex(key.as_bytes())[..8])
}

fn dur(
    suite: &str,
    field: &'static str,
    v: &Option<String>,
    default: Duration,
) -> Result<u64, ConfigError> {
    match v {
        None => Ok(default.as_millis() as u64),
        Some(s) => parse_duration(s)
            .map(|d| d.as_millis() as u64)
            .ok_or_else(|| ConfigError::Duration {
                suite: suite.into(),
                field,
                value: s.clone(),
            }),
    }
}

/// The test runner a select command calls, as far as its filter option
/// shows: the same evidence `framework_filter` writes the filter for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runner {
    Go,
    Js,
    Pytest,
    Surefire,
    Vstest,
    Other,
}

/// A command line's words, cut at whitespace, quotes and shell operators
/// (a wrapper's quoted argument is cut too).
fn loose_words(command: &str) -> impl Iterator<Item = &str> {
    command
        .split(|c: char| c.is_whitespace() || "\"';&|()".contains(c))
        .filter(|w| !w.is_empty())
}

/// Whether a command calls pytest as a program (`pytest`, `venv/bin/pytest`,
/// `python -m pytest`, inside a wrapper's quoted argument too), not a word
/// that holds its name (`cd pytest-plugin`, `test:pytest`).
fn calls_pytest(command: &str) -> bool {
    loose_words(command).any(|w| matches!(w.rsplit('/').next(), Some("pytest" | "py.test")))
}

/// Whether the filter is given to one of `options` (`-t "$PROVA_FILTER"`,
/// `--testNamePattern=$PROVA_FILTER`, `-t '^'"$PROVA_FILTER"'$'`, inside a
/// wrapper's quoted argument too): docker's own `-t` is followed by
/// something else.
fn filter_option(command: &str, options: &[&str]) -> bool {
    let given = |words: &[&str]| {
        words.iter().enumerate().any(|(i, w)| {
            options.iter().any(|o| {
                // `-t X`, `--opt=X`, `--opt="X"` (cut at the quote).
                let value = match w.strip_prefix(o) {
                    Some("") | Some("=") => words.get(i + 1).copied(),
                    Some(r) => r.strip_prefix('='),
                    None => None,
                };
                value.is_some_and(|v| v.contains("PROVA_FILTER"))
            })
        })
    };
    // The shell's own words keep a quoted anchor with the filter; words cut
    // at quotes reach into a wrapper's quoted argument.
    let shell = shell_words(command);
    given(&shell.iter().map(String::as_str).collect::<Vec<_>>())
        || given(&loose_words(command).collect::<Vec<_>>())
}

pub fn runner(command: &str) -> Runner {
    if command.contains(" -run ") || command.contains(" -run=") {
        Runner::Go
    } else if command.contains("FullyQualifiedName") {
        Runner::Vstest
    } else if filter_option(command, &["-t", "--testNamePattern"]) {
        // pytest has no `-t`: `jest --roots pytest -t ...`, `npm test --
        // -t ...` run Jest; `docker exec -t c pytest -k ...` runs pytest.
        Runner::Js
    } else if calls_pytest(command) {
        Runner::Pytest
    } else if command.contains("-Dtest=") {
        Runner::Surefire
    } else {
        Runner::Other
    }
}

/// A test named the way prova prints it (`calc.CalcTest::divides`,
/// `example.com/calc::TestAdd`), written in the syntax of the select
/// command's framework (round 10: Maven got prova's name unchanged and ran
/// nothing). Framework syntax already given passes through unchanged.
pub fn framework_filter(command: &str, filter: &str) -> String {
    framework_filter_in(command, filter, None)
}

/// `framework_filter` where the command runs: a Go word that names a package
/// directory of `cwd` selects that package (as before; a test of the same
/// name loses to the directory).
pub fn framework_filter_in(command: &str, filter: &str, cwd: Option<&Path>) -> String {
    let translated = translate_filter(command, filter, cwd);
    // A selection never widens: a name that translates to nothing (a case
    // `(x)` cut to its empty method, a trailing `::`) would match every
    // test in the framework's own filter, so it stays as it was given.
    if translated.trim().is_empty() {
        filter.to_owned()
    } else {
        translated
    }
}

fn translate_filter(command: &str, filter: &str, cwd: Option<&Path>) -> String {
    let runner = runner(command);
    if runner == Runner::Go {
        // A pattern the user wrote (`^TestDiv`) passes through.
        if filter.starts_with('^') {
            return filter.to_owned();
        }
        // `go test -run` matches test names, not packages: a package runs
        // every test, and the run is checked for that package's.
        if go_package_selection(filter, cwd) {
            return ".".to_owned();
        }
        return go_run_pattern(go_test_part(filter));
    }
    // A parameterized case (`divides(int, int, int)[2]`, `Adds(a: 1)`)
    // selects its method: Surefire and VSTest filters name methods.
    let method = |leaf: &str| -> String {
        let cut = leaf.find(['(', '[']).unwrap_or(leaf.len());
        leaf[..cut].trim_end().to_owned()
    };
    if runner == Runner::Vstest && !filter.contains("::") {
        // VSTest names a case `Ns.Class.Method(args)`.
        return method(filter);
    }
    // Vitest and Jest `-t` match the full name, describe blocks joined by
    // spaces: the name prova shows (`calc > divides`, with or without its
    // file) selects with spaces (round 14: it matched nothing).
    if runner == Runner::Js {
        let leaf = split_node(filter).1;
        // `-t` is a regular expression: a name with `(1, 2)` is a literal
        // unless the user wrote a pattern (`^add`, `sub$`) (round 15).
        if leaf.starts_with('^') || leaf.ends_with('$') {
            return leaf.replace(" > ", " ");
        }
        // Vitest 5 joins describe blocks with ` > `, older Vitest and Jest
        // with a space: one pattern matches either (round 17).
        return leaf
            .split(" > ")
            .map(regex_escape)
            .collect::<Vec<_>>()
            .join("(?: > | )");
    }
    let k = command.contains(" -k ");
    if runner == Runner::Pytest && k && !filter.contains("::") {
        // pytest's `-k` matches a module by its file's name, not its path,
        // and a class by its own name: the file or class itself also goes
        // to pytest positionally (`pytest_node`), and the run is checked.
        if filter.ends_with(".py") {
            return filter.rsplit('/').next().unwrap_or(filter).to_owned();
        }
        if filter.contains('.')
            && filter
                .chars()
                .all(|c| c.is_alphanumeric() || "_.".contains(c))
        {
            return filter.rsplit('.').next().unwrap_or(filter).to_owned();
        }
    }
    let (Some(head), leaf) = split_node(filter) else {
        return filter.to_owned();
    };
    if runner == Runner::Surefire {
        // Surefire: Class#method (package-qualified class is fine).
        format!("{head}#{}", method(leaf))
    } else if runner == Runner::Vstest {
        format!("{head}.{}", method(leaf))
    } else if k {
        // pytest -k: the test's own name; a class (`TestCls::test_a`) is not
        // part of a `-k` word, and a parameter id (spaces, brackets) cannot
        // be one, so its test function selects (the node id, when it
        // resolves, narrows it to the case).
        // A parameter id that is one `-k` identifier (no space, `$`, `=`...)
        // stays as it was.
        let cut = leaf.find('[').unwrap_or(leaf.len());
        let func = leaf[..cut].rsplit("::").next().unwrap_or(leaf);
        let named = if cut < leaf.len() {
            format!("{func}{}", &leaf[cut..])
        } else {
            func.to_owned()
        };
        let k_word = |w: &str| {
            w.chars()
                .all(|c| c.is_alphanumeric() || "_:+-.[]\\/".contains(c))
        };
        if k_word(&named) { named } else { method(func) }
    } else {
        filter.to_owned()
    }
}

/// The directory pytest runs in: the last `cd` target of the command that
/// exists below `cwd`, else `cwd`. None when the command moves somewhere
/// that is not there (inside a container, say): no file can be resolved.
fn pytest_dir(command: &str, cwd: &Path) -> Option<PathBuf> {
    match cd_targets(command).last() {
        None => Some(cwd.to_owned()),
        Some(t) => {
            let d = cwd.join(t);
            d.is_dir().then_some(d)
        }
    }
}

/// Whether the node id would reach pytest as unquoted words behind a
/// wrapper (`./dev python3 -m pytest -k ... ${PROVA_NODE:+...}`): the
/// wrapper's `sh -c "$*"` splits it again, so a node with a space, `$`, a
/// quote, a parenthesis or a backslash breaks. Quoted-argument templates
/// (`$PROVA_NODE_Q`) and a command that starts with the runner itself
/// (`pytest`, `py.test`, `python -m pytest`) are safe.
fn unquoted_through_a_wrapper(command: &str) -> bool {
    if command.contains("PROVA_NODE_Q") {
        return false;
    }
    let words: Vec<&str> = command.split_whitespace().collect();
    let first = words.first().copied().unwrap_or("");
    let program = first.rsplit('/').next().unwrap_or(first);
    // `python -m pytest` is the runner; another Python script is a wrapper
    // that may join its arguments into a shell string.
    let python_m_pytest = program.starts_with("python")
        && words.get(1) == Some(&"-m")
        && words.get(2) == Some(&"pytest");
    !(program == "pytest" || program == "py.test" || python_m_pytest)
}

/// The node id pytest takes positionally for a selection that names one
/// test or case, if a real file resolves for it: a node id as given
/// (`tests/test_calc.py::test_add[2-3]`), or prova's name
/// (`tests.test_calc.TestCalc::test_add[2-3]`) with the longest dotted
/// prefix that is a `.py` file turned into its path and the rest
/// `::`-joined (`tests/test_calc.py::TestCalc::test_add[2-3]`). None for a
/// plain substring, for a command that does not run pytest, and when no
/// file resolves: the `-k` form is then all that is used.
pub fn pytest_node(command: &str, filter: &str, cwd: &Path) -> Option<String> {
    if !command.contains("pytest") {
        return None;
    }
    // A test or case (`file::name`), or a file or class on its own
    // (`tests/test_calc.py`, `tests.test_calc.TestCalc`).
    let (head, rest) = match filter.split_once("::") {
        Some((_, "")) => return None,
        Some((h, r)) => (h, Some(r)),
        None if filter.ends_with(".py") || filter.contains('.') => (filter, None),
        None => return None,
    };
    let dir = pytest_dir(command, cwd)?;
    if unquoted_through_a_wrapper(command)
        && filter.contains(|c: char| c.is_whitespace() || "\\'\"$()".contains(c))
    {
        return None;
    }
    if head.ends_with(".py") {
        return dir.join(head).is_file().then(|| filter.to_owned());
    }
    if head.is_empty()
        || !head
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '.')
    {
        return None;
    }
    let parts: Vec<&str> = head.split('.').collect();
    (1..=parts.len()).rev().find_map(|n| {
        let path = format!("{}.py", parts[..n].join("/"));
        dir.join(&path).is_file().then(|| {
            let classes: String = parts[n..].iter().map(|c| format!("::{c}")).collect();
            match rest {
                Some(rest) => format!("{path}{classes}::{rest}"),
                None => format!("{path}{classes}"),
            }
        })
    })
}

/// prova's name for a pytest node id (`tests/test_calc.py::TestCalc::test_add`
/// is `tests.test_calc.TestCalc::test_add`); anything else unchanged.
pub fn pytest_prova_name(filter: &str) -> String {
    let Some((head, rest)) = filter.split_once("::") else {
        return filter.to_owned();
    };
    if !head.ends_with(".py") {
        return filter.to_owned();
    }
    let cut = rest.find('[').unwrap_or(rest.len());
    let (path, param) = rest.split_at(cut);
    let mut names: Vec<&str> = path.split("::").collect();
    let func = names.pop().unwrap_or("");
    let mut module = head.trim_end_matches(".py").replace('/', ".");
    for c in names {
        module.push('.');
        module.push_str(c);
    }
    format!("{module}::{func}{param}")
}

/// The words after `cd` or `pushd` in a command line: where it may move.
pub fn cd_targets(command: &str) -> Vec<String> {
    let words: Vec<&str> = command
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')'))
        .map(|w| w.trim_matches(['"', '\'']))
        .filter(|w| !w.is_empty())
        .collect();
    words
        .windows(2)
        .filter(|w| matches!(w[0], "cd" | "pushd"))
        .map(|w| w[1].to_owned())
        .collect()
}

/// A source file extension that makes the text before `::` a file.
const FILE_EXTS: [&str; 7] = [".py", ".js", ".ts", ".jsx", ".tsx", ".mjs", ".cjs"];

/// A selection as `(head, leaf)`. A node id names its file first
/// (`tests/test_calc.py::test_param[a b-c::d]`): split after the file, so a
/// `::` inside a parameter id stays in the leaf. Otherwise the last `::`.
fn split_node(filter: &str) -> (Option<&str>, &str) {
    if let Some((head, rest)) = filter.split_once("::")
        && FILE_EXTS.iter().any(|e| head.ends_with(e))
    {
        return (Some(head), rest);
    }
    match filter.rsplit_once("::") {
        Some((h, l)) => (Some(h), l),
        None => (None, filter),
    }
}

/// A name as a literal in a JavaScript regular expression.
fn regex_escape(name: &str) -> String {
    let mut p = String::with_capacity(name.len());
    for c in name.chars() {
        if "\\.+*?()|[]{}^$".contains(c) {
            p.push('\\');
        }
        p.push(c);
    }
    p
}

/// Whether a name is a Go test's: `Test`, `Example`, `Fuzz` or
/// `Benchmark`, and then no lowercase letter (`TestFiles`, `Test_x`; not
/// `Tests` or `Testing`).
pub fn go_test_name(name: &str) -> bool {
    ["Test", "Example", "Fuzz", "Benchmark"].iter().any(|p| {
        name.strip_prefix(p)
            .is_some_and(|r| !r.starts_with(|c: char| c.is_lowercase()))
    })
}

/// A Go selection of a package (`example.com/m/pkg`, `./pkg`, `pkg/sub`):
/// a path with a directory in it, no test name, no pattern the user wrote.
/// A plain word (`Foo`, `calc`) is a test name, not a package: it selects
/// that name and, if nothing has it, nothing (issue #176: it used to widen
/// to every test). A path whose first segment is capitalized (`Foo/bar`)
/// is read as a subtest.
pub fn go_package_selection(sel: &str, cwd: Option<&Path>) -> bool {
    // A word that names a package directory of the module (`calc` for
    // `./calc`) is that package, whatever else it could be.
    if let Some(dir) = cwd
        && go_package_dir(dir, sel)
    {
        return true;
    }
    // A pattern (`(TestA|TestB)`, `.*Foo`) is the user's, not a path.
    let path = sel
        .chars()
        .all(|c| c.is_alphanumeric() || "_-./~".contains(c));
    if !path || sel.contains("::") {
        return false;
    }
    let rooted = sel.strip_prefix("./");
    let body = rooted.unwrap_or(sel);
    let first = body.split('/').next().unwrap_or("");
    if first.is_empty() || go_test_name(first) {
        return false;
    }
    rooted.is_some() || (body.contains('/') && !first.starts_with(char::is_uppercase))
}

/// Whether `sel` names a directory of `cwd` with Go files in it.
fn go_package_dir(cwd: &Path, sel: &str) -> bool {
    let rel = sel.trim_start_matches("./");
    if rel.is_empty()
        || rel.contains("..")
        || !rel
            .chars()
            .all(|c| c.is_alphanumeric() || "_-./~".contains(c))
    {
        return false;
    }
    std::fs::read_dir(cwd.join(rel)).is_ok_and(|mut d| {
        d.any(|e| {
            e.is_ok_and(|e| e.path().extension().is_some_and(|x| x == "go") && e.path().is_file())
        })
    })
}

/// A Go selection's test without its package: after the first `::` when
/// a test name follows (a package path has no `::`; a subtest name may:
/// `pkg::TestTable/a::b`).
pub fn go_test_part(filter: &str) -> &str {
    match filter.split_once("::") {
        Some((_, rest)) if go_test_name(rest.split('/').next().unwrap_or("")) => rest,
        _ => filter,
    }
}

/// `go test -run` takes one regular expression per subtest level, split
/// on `/`: each level of the name becomes a literal, anchored pattern, so
/// exactly that test runs (`TestEcho` no longer runs `TestEchoClient`, and
/// a `(` in a subtest name is not an invalid regexp).
fn go_run_pattern(name: &str) -> String {
    name.split('/')
        .map(|level| {
            let mut p = String::from("^");
            for c in level.chars() {
                if "\\.+*?()|[]{}^$".contains(c) {
                    p.push('\\');
                }
                p.push(c);
            }
            p.push('$');
            p
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// `s` as one single-quoted shell word: nothing in it expands.
pub fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// A shell word of the form `NAME=value`.
pub(crate) fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// A shell line's words as the shell would cut them, without expanding
/// anything: single quotes keep everything; double quotes keep everything
/// but `\"`, `\\`, `\$` and ``\` ``; a backslash outside quotes keeps the
/// next character; unquoted whitespace ends a word. An unclosed quote runs
/// to the end of the line. Joined text cannot say where a word ends
/// (`-e "X=a --name b"` is one word); this can.
pub fn shell_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut started = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                started = true;
                for q in chars.by_ref() {
                    if q == '\'' {
                        break;
                    }
                    cur.push(q);
                }
            }
            '"' => {
                started = true;
                while let Some(q) = chars.next() {
                    match q {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some('\n') => {}
                            Some(n @ ('"' | '\\' | '$' | '`')) => cur.push(n),
                            Some(n) => {
                                cur.push('\\');
                                cur.push(n);
                            }
                            None => cur.push('\\'),
                        },
                        _ => cur.push(q),
                    }
                }
            }
            '\\' => match chars.next() {
                Some('\n') => {}
                Some(n) => {
                    started = true;
                    cur.push(n);
                }
                None => {
                    started = true;
                    cur.push('\\');
                }
            },
            c if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            c => {
                started = true;
                cur.push(c);
            }
        }
    }
    if started {
        words.push(cur);
    }
    words
}

/// A select template with `{filter}` filled in as a variable. Unquoted it
/// is `"$PROVA_FILTER"`, one word. Inside a double-quoted argument (a
/// wrapper's `./dev "pytest -k {filter}"`) a nested `"` would close the
/// argument, and the value would be parsed again by the inner shell: it
/// goes in as `$PROVA_FILTER_Q`, the value already single-quoted, so it
/// reaches the inner shell as one unexpanded word (round 17).
fn fill_filter(template: &str) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let (mut single, mut double, mut escaped) = (false, false, false);
    let mut rest = template;
    while let Some(c) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("{node}") {
            // Nothing when unset: no empty argument reaches the command.
            out.push_str(if double {
                "$PROVA_NODE_Q"
            } else {
                "${PROVA_NODE:+\"$PROVA_NODE\"}"
            });
            rest = after;
            escaped = false;
            continue;
        }
        if let Some(after) = rest.strip_prefix("{filter}") {
            out.push_str(if double {
                "$PROVA_FILTER_Q"
            } else {
                "\"$PROVA_FILTER\""
            });
            rest = after;
            escaped = false;
            continue;
        }
        if escaped {
            escaped = false;
        } else if c == '\\' && !single {
            escaped = true;
        } else if c == '\'' && !double {
            single = !single;
        } else if c == '"' && !single {
            double = !double;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// A key ADR 0041 removed is the user's mistake, found at load and naming
/// the suite (exit 2), not silently ignored.
fn check_removed_keys(table: &toml::Table) -> Result<(), ConfigError> {
    let Some(suites) = table.get("suite").and_then(toml::Value::as_table) else {
        return Ok(());
    };
    for (name, s) in suites {
        for key in ["pass", "fail"] {
            if s.get(key).is_some() {
                return Err(ConfigError::RemovedKey {
                    suite: name.clone(),
                    key,
                });
            }
        }
    }
    Ok(())
}

impl Config {
    pub fn suite(&self, name: &str) -> Result<&SuiteConfig, ConfigError> {
        self.suite.get(name).ok_or_else(|| {
            let known: Vec<&str> = self.suite.keys().map(String::as_str).collect();
            ConfigError::UnknownSuite(
                name.into(),
                if known.is_empty() {
                    "none".into()
                } else {
                    known.join(", ")
                },
            )
        })
    }

    pub fn run_spec(&self, name: &str, selection: Option<&str>) -> Result<RunSpec, ConfigError> {
        let s = self.suite(name)?;
        let command = match selection {
            None => s.run.clone(),
            Some(f) => {
                if f.trim().is_empty() || f.starts_with('-') || f.chars().any(char::is_control) {
                    return Err(ConfigError::BadSelection(f.into()));
                }
                // The filter is passed in PROVA_FILTER and expanded by the shell
                // as one quoted word; its text never becomes shell syntax.
                let template = s.select.as_ref().ok_or_else(|| {
                    // Point to a suite that can (round 8).
                    let other: Vec<&String> = self
                        .suite
                        .iter()
                        .filter(|(n, x)| *n != name && x.select.is_some())
                        .map(|(n, _)| n)
                        .collect();
                    ConfigError::NoSelect(
                        name.into(),
                        other
                            .first()
                            .map(|o| format!("; suite `{o}` can: prova run {o} --select <test>"))
                            .unwrap_or_default(),
                    )
                })?;
                // A pytest node id also goes to pytest as its own argument
                // (`{node}`, empty unless a real file resolves): `-k` alone
                // rejects `::` and `[..]` ids or matches loosely (round 18).
                // `-k` stays, so a template with paths of its own keeps
                // selecting by name.
                if (f.contains("::") || f.contains('.'))
                    && template.contains("pytest")
                    && template.contains("-k {filter}")
                {
                    fill_filter(&template.replace("-k {filter}", "-k {filter} {node}"))
                } else {
                    fill_filter(template)
                }
            }
        };
        let default_stall = s.size.map(Size::stall_after).unwrap_or(DEFAULT_STALL_AFTER);
        let inject = s
            .inject
            .iter()
            .filter(|r| selection.is_none() || recipe_applies(r, &command))
            .cloned()
            .collect();
        Ok(RunSpec {
            command: CommandSpec::Shell(command),
            size: s.size,
            selection: selection.map(str::to_owned),
            stall_after_ms: dur(name, "stall_after", &s.stall_after, default_stall)?,
            kill_after_ms: dur(name, "kill_after", &s.kill_after, DEFAULT_KILL_AFTER)?,
            lock_wait_max_ms: s
                .lock_wait_max
                .is_some()
                .then(|| dur(name, "lock_wait_max", &s.lock_wait_max, DEFAULT_KILL_AFTER))
                .transpose()?,
            results: s.results.clone(),
            adapter: s.adapter.clone(),
            // A recipe for a tool the select command does not run is not
            // injected there (round 16: gotestsum's stream for a plain `go
            // test -json` select made every selected pass a warning).
            inject,
            keep_output: false,
            expect_tests: s.expect_tests,
        })
    }
}

#[cfg(test)]
mod filter_tests {
    /// Issue #176: a Go selection that is a plain word (`Foo`, a name prova
    /// does not know) became `.` and ran everything. Matrix: framework x
    /// selection shape; the invariant is that no translation is empty or a
    /// match-all, and that a Go name selects that name, anchored and escaped.
    #[test]
    fn a_selection_never_widens_to_run_all_in_any_framework() {
        use super::framework_filter as f;
        let commands = [
            ("go", "go test -json -run \"$PROVA_FILTER\" ./..."),
            ("pytest", "python3 -m pytest -k \"$PROVA_FILTER\""),
            ("jest", "npx jest -t \"$PROVA_FILTER\""),
            ("vitest", "npx vitest run -t \"$PROVA_FILTER\""),
            ("surefire", "mvn -q test -Dtest=\"$PROVA_FILTER\""),
            (
                "vstest",
                "dotnet test --filter \"FullyQualifiedName~$PROVA_FILTER\"",
            ),
            ("other", "make test TESTS=\"$PROVA_FILTER\""),
        ];
        let shapes = [
            "Foo",
            "zzz_unknown",
            "calc",
            "pkg::Foo",
            "pkg::Foo/bar",
            "Foo/bar",
            "a.b(c)+[d]*",
            "(x)",
            "[1]",
            "pkg::",
            "Foo::",
            "::Foo",
            ".",
            "..",
            "./",
            ".*",
            "a b",
        ];
        for (fw, cmd) in commands {
            for shape in shapes {
                let got = f(cmd, shape);
                // `-k .`, `~.` and `-Dtest=.` are substring filters the user
                // wrote, and their own: prova translates only Go and JS
                // selections into patterns.
                let dots = shape.starts_with('.') && !matches!(fw, "go" | "jest" | "vitest");
                assert!(
                    !got.trim().is_empty()
                        && (dots || !matches!(got.as_str(), "." | ".*" | "^" | "$" | "^$")),
                    "{fw}: {shape:?} widened to {got:?}"
                );
            }
        }
        let go = commands[0].1;
        assert_eq!(f(go, "Foo"), "^Foo$");
        assert_eq!(f(go, "calc"), "^calc$");
        assert_eq!(f(go, "zzz_unknown"), "^zzz_unknown$");
        // An unknown name after `::` stays whole: it matches nothing, not all.
        assert_eq!(f(go, "pkg::Foo/bar"), "^pkg::Foo$/^bar$");
        assert_eq!(f(go, "Foo/bar"), "^Foo$/^bar$");
        assert_eq!(f(go, "."), r"^\.$");
        assert_eq!(f(go, ".*"), r"^\.\*$");
        assert_eq!(f(go, "a.b(c)+[d]*"), r"^a\.b\(c\)\+\[d\]\*$");
        // A package path still selects its package, and says so in the check.
        assert_eq!(f(go, "example.com/m/pkg"), ".");
        assert_eq!(f(go, "./pkg"), ".");
        assert!(super::go_package_selection("internal/foo", None));
        assert!(!super::go_package_selection("Foo", None));
        assert!(!super::go_package_selection(".", None));
        assert!(!super::go_package_selection("Foo/bar", None));
    }

    /// A plain word that names a package directory of the module (`calc` for
    /// `./calc`) is that package, not a test name that would match nothing.
    /// Matrix, the word x what the directory holds: a root package with Go
    /// files (package); a directory with no Go files (a test name); no
    /// directory (a test name); a directory and a test of one name (the
    /// directory wins, as it always did).
    #[test]
    fn a_go_word_that_names_a_package_directory_selects_the_package() {
        use super::framework_filter_in as f;
        let go = "go test -json -run \"$PROVA_FILTER\" ./...";
        let root = std::env::temp_dir().join(format!("prova-gopkg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["calc", "docs", "Echo"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("calc/calc_test.go"), "package calc\n").unwrap();
        std::fs::write(root.join("Echo/echo.go"), "package echo\n").unwrap();
        std::fs::write(root.join("docs/readme.md"), "x\n").unwrap();
        let at = Some(root.as_path());
        assert_eq!(f(go, "calc", at), ".", "root package");
        assert_eq!(f(go, "./calc", at), ".");
        assert_eq!(f(go, "docs", at), "^docs$", "no Go files: a test name");
        assert_eq!(f(go, "nope", at), "^nope$", "no directory: a test name");
        assert_eq!(f(go, "calc", None), "^calc$", "no place to look");
        // A directory and a test named alike: the directory wins.
        assert_eq!(f(go, "Echo", at), ".");
        assert_eq!(f(go, "TestEcho", at), "^TestEcho$");
        // The directory check never leaves the module.
        assert!(!super::go_package_dir(&root, "../calc"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Owner's e2e suite: `go test -run` takes a regular expression per
    /// subtest level, so a name was a pattern: `(` made an invalid regexp,
    /// `.` matched anything, and `TestEcho` also ran `TestEchoClient`.
    #[test]
    fn a_go_test_name_selects_exactly_that_test() {
        use super::framework_filter as f;
        let go = "go test -json -run \"$PROVA_FILTER\" ./tests/scenarios -args --parallel";
        assert_eq!(f(go, "TestEcho"), "^TestEcho$");
        assert_eq!(
            f(go, "TestPod/pod_recovers_on_timeout(5s)/wait_for_v1.2+#01"),
            r"^TestPod$/^pod_recovers_on_timeout\(5s\)$/^wait_for_v1\.2\+#01$"
        );
        assert_eq!(
            f(go, "example.com/clm/tests::TestA/case_[x]|y"),
            r"^TestA$/^case_\[x\]\|y$"
        );
        assert_eq!(f("go test -run=$PROVA_FILTER ./...", "TestB"), "^TestB$");
        // A pattern the user wrote is theirs.
        assert_eq!(f(go, "^TestEcho"), "^TestEcho");
    }

    /// Issue #137: a Go package selected nothing (its path became a test
    /// pattern), and a subtest named with `::` was cut at that `::`.
    #[test]
    fn a_go_package_or_a_subtest_with_colons_selects() {
        use super::framework_filter as f;
        let go = "go test -json -run \"$PROVA_FILTER\" ./...";
        assert_eq!(f(go, "example.com/gp/a"), ".");
        assert_eq!(f(go, "./a"), ".");
        assert_eq!(
            f(go, "example.com/gp/a::TestTable/a::b"),
            "^TestTable$/^a::b$"
        );
        assert_eq!(f(go, "TestTable/a::b"), "^TestTable$/^a::b$");
        assert_eq!(f(go, "TestMod/y::TestMod"), "^TestMod$");
        assert_eq!(f(go, "TestEcho"), "^TestEcho$");
    }

    /// Issue #137: a pytest file by its path, or a class by prova's name,
    /// went to `-k` whole and deselected everything (exit 5).
    #[test]
    fn a_pytest_file_or_class_selects_by_its_own_name() {
        use super::framework_filter as f;
        let k = "python3 -m pytest -k \"$PROVA_FILTER\"";
        assert_eq!(f(k, "tests/test_calc_more.py"), "test_calc_more.py");
        assert_eq!(f(k, "test_calc_more.py"), "test_calc_more.py");
        assert_eq!(f(k, "tests.test_calc.TestCalc"), "TestCalc");
        assert_eq!(f(k, "test_add"), "test_add");
    }

    /// Review of #137: the runner decides the filter. `docker exec -t`
    /// runs pytest, not Jest; a dotted name is narrowed only for pytest
    /// (unittest's `-k` matches the whole dotted id); a Go pattern with
    /// regex characters is no package.
    #[test]
    fn the_runner_decides_the_filter() {
        use super::{Runner, framework_filter as f, runner};
        let dk = "docker exec -t c pytest -k \"$PROVA_FILTER\"";
        assert_eq!(runner(dk), Runner::Pytest);
        assert_eq!(f(dk, "tests/test_calc.py::test_add[1]"), "test_add[1]");
        let make = "make test ARGS=\"-k $PROVA_FILTER\"";
        assert_eq!(f(make, "tests.test_x.TestCls"), "tests.test_x.TestCls");
        let ut = "python -m unittest -k \"$PROVA_FILTER\"";
        assert_eq!(f(ut, "pkg.mod.Class.test_x"), "pkg.mod.Class.test_x");
        let go = "go test -run \"$PROVA_FILTER\" ./...";
        assert_eq!(f(go, "(TestA|TestB)"), r"^\(TestA\|TestB\)$");
        // `pytest` as a program, not inside another word.
        let mvn = "cd pytest-plugin && mvn test -Dtest=\"$PROVA_FILTER\"";
        assert_eq!(runner(mvn), Runner::Surefire);
        assert_eq!(
            runner("npm run test:pytest -- -t \"$PROVA_FILTER\""),
            Runner::Js
        );
        assert_eq!(
            runner("./dev \"python3 -m pytest -k $PROVA_FILTER_Q\""),
            Runner::Pytest
        );
        assert_eq!(runner("venv/bin/pytest -k x"), Runner::Pytest);
        let roots = "npx jest --ci --roots pytest -t \"$PROVA_FILTER\"";
        assert_eq!(runner(roots), Runner::Js);
        assert_eq!(runner("docker exec -t c pytest -k x"), Runner::Pytest);
        // The option the filter is given to says it: Jest behind `npm
        // test`, and docker's own `-t` before pytest.
        let npm = "npm test -- --roots pytest -t \"$PROVA_FILTER\"";
        assert_eq!(runner(npm), Runner::Js);
        // An anchor quoted around the filter is still `-t`'s value.
        assert_eq!(runner("npx jest -t '^'\"$PROVA_FILTER\"'$'"), Runner::Js);
        let dk =
            "docker run -t -v \"$PWD\":/jest -w /jest img python -m pytest -k \"$PROVA_FILTER\"";
        assert_eq!(runner(dk), Runner::Pytest);
        assert_eq!(
            runner("docker run -t img pytest \"$PROVA_FILTER\""),
            Runner::Pytest
        );
        assert_eq!(
            runner("npx jest --testNamePattern=\"$PROVA_FILTER\""),
            Runner::Js
        );
    }

    /// Round 13 (Java, C#): a parameterized case named as prova shows it
    /// (`divides(int, int, int)[2]`, `LengthMatches(s: "x/y", len: 3)`)
    /// matched nothing: Surefire selects `Class#method`, VSTest filters
    /// by method name. The case selects its method (all of its cases).
    #[test]
    fn a_parameterized_case_selects_its_method() {
        use super::framework_filter as f;
        assert_eq!(
            f(
                "mvn -q test -Dtest=\"$PROVA_FILTER\"",
                "calc.CalcParamTest::divides(int, int, int)[2]"
            ),
            "calc.CalcParamTest#divides"
        );
        assert_eq!(
            f(
                "dotnet test --filter \"FullyQualifiedName~$PROVA_FILTER\"",
                "Calc.TheoryTests.LengthMatches(s: \"x/y\", len: 3)"
            ),
            "Calc.TheoryTests.LengthMatches"
        );
        assert_eq!(
            f(
                "dotnet test --filter \"FullyQualifiedName~$PROVA_FILTER\"",
                "Calc.TheoryTests::LengthMatches(s: \"x/y\", len: 3)"
            ),
            "Calc.TheoryTests.LengthMatches"
        );
    }

    /// Round 14: Vitest and Jest show `calc > divides`; their `-t` joins the
    /// describe blocks with a space, whether or not the file is named.
    #[test]
    fn a_vitest_or_jest_name_selects_with_spaces() {
        use super::framework_filter as f;
        let vitest = "npx vitest run --reporter=default -t \"$PROVA_FILTER\"";
        assert_eq!(f(vitest, "calc > divides"), "calc(?: > | )divides");
        assert_eq!(
            f(vitest, "src/calc.test.ts::calc > divides"),
            "calc(?: > | )divides"
        );
        assert_eq!(f(vitest, "plain"), "plain");
        assert_eq!(
            f("npx jest --ci -t \"$PROVA_FILTER\"", "a > b > c"),
            "a(?: > | )b(?: > | )c"
        );
        assert_eq!(
            f("jest --testNamePattern \"$PROVA_FILTER\"", "a > b"),
            "a(?: > | )b"
        );
    }

    /// Round 15: `-t` takes a regular expression; a test named
    /// `add(1, 2) -> 3` selected nothing.
    #[test]
    fn a_vitest_or_jest_name_is_escaped_for_the_regex() {
        use super::framework_filter as f;
        let jest = "npx jest -t \"$PROVA_FILTER\"";
        assert_eq!(f(jest, "add(1, 2) -> 3"), r"add\(1, 2\) -> 3");
        assert_eq!(
            f(jest, "src/x.test.ts::math > add(1, 2) -> 3"),
            r"math(?: > | )add\(1, 2\) -> 3"
        );
        assert_eq!(
            f(jest, "$a/b `c` 'd' %x $(rm)"),
            r"\$a/b `c` 'd' %x \$\(rm\)"
        );
        assert_eq!(f(jest, "a.b+c"), r"a\.b\+c");
        // A pattern the user wrote is theirs.
        assert_eq!(f(jest, "^add|sub$"), "^add|sub$");
    }

    /// Round 17 (Vitest 5): `-t` matches the name joined with ` > `; older
    /// versions and Jest join with spaces. One pattern matches both.
    #[test]
    fn a_nested_vitest_name_matches_in_both_joins() {
        use super::framework_filter as f;
        let vitest = "npx vitest run -t \"$PROVA_FILTER\"";
        let p = f(vitest, "suite > inner > works");
        assert_eq!(p, "suite(?: > | )inner(?: > | )works");
        assert_eq!(
            f(vitest, "src/a/x.test.js::math > ops > adds"),
            "math(?: > | )ops(?: > | )adds"
        );
    }

    /// Round 17: pytest prints node ids; `::` can also sit in a parameter id.
    #[test]
    fn a_pytest_node_id_selects_the_test_name() {
        use super::framework_filter as f;
        let py = "python3 -m pytest -v -k \"$PROVA_FILTER\"";
        assert_eq!(f(py, "tests/test_calc.py::test_ok"), "test_ok");
        assert_eq!(f(py, "tests.test_calc::test_ok"), "test_ok");
        assert_eq!(
            f(py, "tests/test_calc.py::test_param[a b-c::d]"),
            "test_param"
        );
        assert_eq!(
            f(py, "tests.test_calc::test_param[x[1]-y]"),
            "test_param[x[1]-y]"
        );
    }

    /// Round 17: `{filter}` inside a double-quoted argument of a wrapper
    /// closed the quote, so the shell split the value, and the container's
    /// shell expanded its `$` again. It goes in single-quoted, unexpanded.
    #[test]
    fn a_filter_inside_a_wrapper_argument_arrives_as_one_quoted_word() {
        use super::*;
        let c: Config = toml::from_str(
            r#"
            [suite.py]
            run = "./dev \"pytest\""
            select = "./dev \"python3 -m pytest -v -k {filter}\""
            [suite.mvn]
            run = "x"
            select = "docker run --rm img sh -c 'mvn -Dtest={filter}' && echo {filter}"
            "#,
        )
        .unwrap();
        let spec = c.run_spec("py", Some("a b")).unwrap();
        assert_eq!(
            spec.command,
            CommandSpec::Shell("./dev \"python3 -m pytest -v -k $PROVA_FILTER_Q\"".into())
        );
        // Outside any quote, and inside single quotes, as before.
        let spec = c.run_spec("mvn", Some("a")).unwrap();
        assert_eq!(
            spec.command,
            CommandSpec::Shell(
                "docker run --rm img sh -c 'mvn -Dtest=\"$PROVA_FILTER\"' && echo \"$PROVA_FILTER\""
                    .into()
            )
        );
        assert_eq!(shell_single_quote("Calc$Div'x y"), r"'Calc$Div'\''x y'");
    }

    #[test]
    fn prova_names_become_framework_filters() {
        use super::framework_filter as f;
        assert_eq!(
            f(
                "mvn -q test -Dtest=\"$PROVA_FILTER\"",
                "calc.CalcTest::divides"
            ),
            "calc.CalcTest#divides"
        );
        assert_eq!(
            f(
                "dotnet test --filter FullyQualifiedName~x",
                "Calc.CalcTests::Adds"
            ),
            "Calc.CalcTests.Adds"
        );
        assert_eq!(
            f(
                "go test -json -run \"$PROVA_FILTER\" ./...",
                "example.com/calc::TestAdd"
            ),
            "^TestAdd$"
        );
        assert_eq!(
            f("mvn -q test -Dtest=\"$PROVA_FILTER\"", "CalcTest#divides"),
            "CalcTest#divides"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suite_with_selection_uses_template() {
        let c: Config = toml::from_str(
            r#"
            [suite.small]
            run = "make test"
            select = "make test TEST={filter}"
            size = "small"
            "#,
        )
        .unwrap();
        let spec = c.run_spec("small", Some("parser")).unwrap();
        assert_eq!(
            spec.command,
            CommandSpec::Shell("make test TEST=\"$PROVA_FILTER\"".into())
        );
        assert_eq!(spec.selection.as_deref(), Some("parser"));
        // Shapes that select nothing nameable are refused (exit 2), never
        // passed on: an empty `-k ""` would match every test.
        for bad in ["-x", "", " ", "\t", "  \n"] {
            assert!(
                matches!(
                    c.run_spec("small", Some(bad)),
                    Err(ConfigError::BadSelection(_))
                ),
                "{bad:?}"
            );
        }
        assert_eq!(spec.stall_after_ms, 20_000);
        // Round 16: a recipe for a tool the select command does not run.
        assert!(super::recipe_applies("gotestsum-json", "make test"));
        assert!(!super::recipe_applies(
            "gotestsum-json",
            "go test -json -count=1 -run \"$PROVA_FILTER\" ./..."
        ));
        assert!(super::recipe_applies(
            "gotestsum-json",
            "gotestsum -- -run x ./..."
        ));
        assert!(matches!(
            c.run_spec("nope", None),
            Err(ConfigError::UnknownSuite(..))
        ));
    }

    /// Round 18: `./dev "cd sub2 && python -m pytest -q"` was shown without
    /// its quotes, so it could not be pasted back.
    #[test]
    fn an_argv_command_is_shown_shell_quoted() {
        let c = CommandSpec::Argv(vec![
            "./dev".into(),
            "cd sub2 && python -m pytest -q".into(),
            "it's".into(),
            "-k".into(),
            "a=b".into(),
        ]);
        assert_eq!(
            c.display(),
            r"./dev 'cd sub2 && python -m pytest -q' 'it'\''s' -k a=b"
        );
        let plain = CommandSpec::Argv(vec!["make".into(), "test".into()]);
        assert_eq!(plain.display(), "make test");
    }

    fn pytest_tree(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("prova-node-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for f in [
            "tests/test_calc.py",
            "tests/test_x.py",
            "sub/tests/test_s.py",
        ] {
            std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            std::fs::write(d.join(f), "").unwrap();
        }
        d
    }

    /// Round 18: a node id or a parametrized case went to `-k`.
    #[test]
    fn a_pytest_node_id_is_also_passed_positionally_when_a_file_resolves() {
        let c: Config = toml::from_str(
            r#"
            [suite.p]
            run = "python3 -m pytest -v"
            select = "python3 -m pytest -v -rfE -k {filter}"
            [suite.w]
            run = "./dev x"
            select = "./dev \"python3 -m pytest -v -k {filter}\""
            [suite.paths]
            run = "pytest tests/"
            select = "pytest tests/ -k {filter}"
            [suite.tox]
            run = "tox"
            select = "tox -k {filter}"
            "#,
        )
        .unwrap();
        let cmd = |s: &str, f: &str| match c.run_spec(s, Some(f)).unwrap().command {
            CommandSpec::Shell(x) => x,
            _ => unreachable!(),
        };
        // `-k` stays; `{node}` adds the node id when one resolves.
        assert_eq!(
            cmd("p", "tests/test_calc.py::test_add"),
            "python3 -m pytest -v -rfE -k \"$PROVA_FILTER\" ${PROVA_NODE:+\"$PROVA_NODE\"}"
        );
        assert_eq!(
            cmd("w", "tests.test_calc::test_add"),
            "./dev \"python3 -m pytest -v -k $PROVA_FILTER_Q $PROVA_NODE_Q\""
        );
        // A plain substring, and a command that is not pytest, are untouched.
        assert_eq!(
            cmd("p", "test_add"),
            "python3 -m pytest -v -rfE -k \"$PROVA_FILTER\""
        );
        assert_eq!(cmd("tox", "a::b"), "tox -k \"$PROVA_FILTER\"");
        // A template with paths of its own keeps selecting by `-k`.
        assert!(cmd("paths", "tests/test_calc.py::test_add").starts_with("pytest tests/ -k "));
        // `-k` takes the function's name: no class, no parameter id.
        let k = "python3 -m pytest -k \"$PROVA_FILTER\"";
        for (sel, want) in [
            ("tests.test_x.TestCls::test_a", "test_a"),
            ("tests/test_x.py::TestCls::test_a", "test_a"),
            (
                "tests.test_params::test_add_cases[two plus $two-2-2-4]",
                "test_add_cases",
            ),
            ("tests/test_p.py::TestCls::test_c[1-2]", "test_c[1-2]"),
            ("tests.test_calc::test_add", "test_add"),
        ] {
            assert_eq!(super::framework_filter(k, sel), want, "{sel}");
        }
    }

    #[test]
    fn a_pytest_node_resolves_only_to_a_file_that_exists() {
        let d = pytest_tree("resolve");
        let node = |cmd: &str, f: &str| super::pytest_node(cmd, f, &d);
        let py = "python3 -m pytest -k x";
        assert_eq!(
            node(py, "tests/test_calc.py::test_add").as_deref(),
            Some("tests/test_calc.py::test_add")
        );
        assert_eq!(node(py, "tests/gone.py::test_add"), None);
        // prova's name for a method of a class: the file is the longest
        // dotted prefix that exists, the rest joins with `::`.
        assert_eq!(
            node(py, "tests.test_x.TestCls::test_a").as_deref(),
            Some("tests/test_x.py::TestCls::test_a")
        );
        assert_eq!(
            node(py, "tests.test_calc::test_add[a b-1]").as_deref(),
            Some("tests/test_calc.py::test_add[a b-1]")
        );
        assert_eq!(node(py, "tests.gone.TestCls::test_a"), None);
        assert_eq!(node("tox -k x", "tests/test_calc.py::test_add"), None);
        // From a `cd` target: pytest's own directory.
        let cd = "cd sub && python3 -m pytest -k x";
        assert_eq!(
            node(cd, "tests.test_s::t").as_deref(),
            Some("tests/test_s.py::t")
        );
        assert_eq!(node(cd, "tests.test_calc::test_add"), None);
        // A `cd` somewhere that is not here (a container): nothing resolves.
        assert_eq!(
            node("cd /nowhere && pytest", "tests.test_calc::test_add"),
            None
        );
        // And back: pytest's node id is prova's name.
        assert_eq!(
            super::pytest_prova_name("tests/test_x.py::TestCls::test_a"),
            "tests.test_x.TestCls::test_a"
        );
        assert_eq!(
            super::pytest_prova_name("tests/test_calc.py::test_add[a::b]"),
            "tests.test_calc::test_add[a::b]"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Issue #137: a pytest file or a class by prova's name also goes to
    /// pytest positionally, so `-k` cannot match beyond it.
    #[test]
    fn a_pytest_file_or_class_is_passed_positionally() {
        let d = pytest_tree("file-class");
        let node = |f: &str| super::pytest_node("python3 -m pytest -k x", f, &d);
        assert_eq!(
            node("tests/test_calc.py").as_deref(),
            Some("tests/test_calc.py")
        );
        assert_eq!(
            node("tests.test_x.TestCls").as_deref(),
            Some("tests/test_x.py::TestCls")
        );
        assert_eq!(node("tests.test_x").as_deref(), Some("tests/test_x.py"));
        assert_eq!(node("tests/gone.py"), None);
        assert_eq!(node("test_add"), None);
        let c: Config = toml::from_str(
            r#"
            [suite.p]
            run = "python3 -m pytest -v"
            select = "python3 -m pytest -v -k {filter}"
            "#,
        )
        .unwrap();
        let cmd = |f: &str| match c.run_spec("p", Some(f)).unwrap().command {
            CommandSpec::Shell(x) => x,
            _ => unreachable!(),
        };
        assert!(cmd("tests/test_calc.py").contains("PROVA_NODE"));
        assert!(cmd("tests.test_x.TestCls").contains("PROVA_NODE"));
        assert!(!cmd("test_add").contains("PROVA_NODE"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Round 18 review: code that reads the command line gets the words, not
    /// the quoted display.
    /// Round 18 review: behind an unquoted wrapper (`./dev` runs `sh -c
    /// "$*"`) a node id with a space or `$` would be split again.
    #[test]
    fn a_node_id_that_a_wrapper_would_split_is_not_passed() {
        let d = pytest_tree("wrapsplit");
        let unq = "./dev python3 -m pytest -k \"$PROVA_FILTER\" ${PROVA_NODE:+\"$PROVA_NODE\"}";
        let q = "./dev \"python3 -m pytest -k $PROVA_FILTER_Q $PROVA_NODE_Q\"";
        let direct = "python3 -m pytest -k \"$PROVA_FILTER\" ${PROVA_NODE:+\"$PROVA_NODE\"}";
        // A Python script that is not pytest may join its argv into a shell
        // string: no exemption for it (review of PR 113).
        let script = "python3 ./dev.py pytest -k \"$PROVA_FILTER\" ${PROVA_NODE:+\"$PROVA_NODE\"}";
        for bad in [
            "tests/test_calc.py::test_add[two plus-1]",
            "tests/test_calc.py::test_add[$two]",
            "tests/test_calc.py::test_add[f(x)]",
            "tests/test_calc.py::test_add[it's]",
            "tests/test_calc.py::test_add[a\\b]",
        ] {
            assert_eq!(super::pytest_node(unq, bad, &d), None, "{bad}");
            assert_eq!(super::pytest_node(script, bad, &d), None, "{bad}");
            assert_eq!(
                super::pytest_node(q, bad, &d).as_deref(),
                Some(bad),
                "{bad}"
            );
            assert_eq!(
                super::pytest_node(direct, bad, &d).as_deref(),
                Some(bad),
                "{bad}"
            );
        }
        let ok = "tests/test_calc.py::test_add[2-3]";
        assert_eq!(super::pytest_node(unq, ok, &d).as_deref(), Some(ok));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Issue 119: words keep their boundaries, as the shell cuts them.
    #[test]
    fn shell_words_cut_a_line_as_the_shell_does() {
        let w = shell_words;
        assert_eq!(
            w("docker run  -e \"X=a --name b\" img"),
            ["docker", "run", "-e", "X=a --name b", "img"]
        );
        assert_eq!(w(r#"a 'b c'd "e\" f" g\ h"#), ["a", "b cd", "e\" f", "g h"]);
        assert_eq!(w("x '' y"), ["x", "", "y"]);
        assert_eq!(w("-v \"/my dir\":/w"), ["-v", "/my dir:/w"]);
        assert_eq!(w("unclosed \"a b"), ["unclosed", "a b"]);
        assert!(w("   ").is_empty());
        let spec = CommandSpec::Shell("docker run --name box img".into());
        assert_eq!(spec.words(), ["docker", "run", "--name", "box", "img"]);
        assert_eq!(CommandSpec::Argv(vec!["a b".into()]).words(), ["a b"]);
    }

    /// The program is a whole word: a path with a space stays one (review
    /// of PR 118); a shell line skips its variable assignments.
    #[test]
    fn the_program_is_the_first_whole_word() {
        let argv = CommandSpec::Argv(vec!["./my tools/make".into(), "test".into()]);
        assert_eq!(argv.program(), "./my tools/make");
        let shell = CommandSpec::Shell("CI=1 make test".into());
        assert_eq!(shell.program(), "make");
        // A quoted assignment value holds a space (issue 119).
        let quoted = CommandSpec::Shell("FOO=\"a b\" make test".into());
        assert_eq!(quoted.program(), "make");
        let single = CommandSpec::Shell("A='x y' B=2 'my tool' go".into());
        assert_eq!(single.program(), "my tool");
    }

    /// A backslash-newline is dropped as the shell does, outside quotes and
    /// inside double quotes; it leaves no empty word (review of PR 128).
    #[test]
    fn shell_words_drop_a_backslash_newline() {
        let w = shell_words;
        assert_eq!(
            w("docker \\\n run --name b img"),
            ["docker", "run", "--name", "b", "img"]
        );
        assert_eq!(w("a\\\nb c"), ["ab", "c"]);
        assert_eq!(w("x \"a\\\nb\" y"), ["x", "ab", "y"]);
    }

    #[test]
    fn the_raw_command_is_the_words_not_the_shell_quoted_display() {
        let go = CommandSpec::Argv(vec![
            "go".into(),
            "test".into(),
            "-run=^TestDiv$".into(),
            "-json".into(),
        ]);
        assert_eq!(go.raw(), "go test -run=^TestDiv$ -json");
        // The display quotes `-run=^TestDiv$`: ` -run=` is no longer found.
        assert!(!go.display().contains(" -run="), "{}", go.display());
        assert_eq!(
            super::framework_filter(&go.raw(), "calc::TestAdd"),
            "^TestAdd$"
        );
        // A word with a space or a quote: the words stay as they are.
        let it = CommandSpec::Argv(vec![
            "docker".into(),
            "exec".into(),
            "it's a ctr".into(),
            "pytest".into(),
        ]);
        assert_eq!(it.raw(), "docker exec it's a ctr pytest");
        assert_eq!(
            crate::resources::container_client(&it.words()),
            Some("docker")
        );
    }

    #[test]
    fn unknown_keys_are_rejected() {
        assert!(toml::from_str::<Config>("[suite.a]\nrun = \"x\"\ntimeout = 3\n").is_err());
    }

    #[test]
    fn implicit_suite_depends_on_command_and_dir() {
        let a = implicit_suite(&["make".into(), "test".into()], ".");
        assert_eq!(a, implicit_suite(&["make".into(), "test".into()], "."));
        assert_ne!(a, implicit_suite(&["make".into(), "check".into()], "."));
        assert_ne!(a, implicit_suite(&["make".into(), "test".into()], "sub"));
    }
}

#[cfg(test)]
mod removed_keys_tests {
    use super::*;

    /// ADR 0041: `pass` and `fail` are gone. An old config says so (exit 2),
    /// naming the suite and the key, instead of ignoring it.
    #[test]
    fn an_old_pass_or_fail_key_is_a_usage_error_naming_it() {
        for key in ["pass = '^boot: ok$'", "fail = 'panic'"] {
            let t: toml::Table =
                toml::from_str(&format!("[suite.boot]\nrun = \"x\"\n{key}\n")).unwrap();
            let e = check_removed_keys(&t).unwrap_err();
            assert!(e.is_usage(), "exit 2");
            let text = e.to_string();
            let name = key.split(' ').next().unwrap();
            assert!(
                text.contains("suite boot")
                    && text.contains(&format!("`{name}`"))
                    && text.contains("ADR 0041"),
                "{text}"
            );
        }
        let ok: toml::Table = toml::from_str("[suite.boot]\nrun = \"x\"\n").unwrap();
        check_removed_keys(&ok).unwrap();
    }

    /// An unknown key's error lists the keys that exist, not the removed
    /// `pass` and `fail`.
    #[test]
    fn the_expected_keys_message_does_not_list_the_removed_ones() {
        let e = toml::from_str::<Config>("[suite.x]\nrun = \"x\"\nfoo = 1\n")
            .unwrap_err()
            .to_string();
        assert!(e.contains("expected one of") && e.contains("`run`"), "{e}");
        assert!(!e.contains("`pass`") && !e.contains("`fail`"), "{e}");
    }
}
