//! Framework detection and `prova.toml` proposals (ADR 0013 section 5).
//! Knowledge of frameworks lives here, next to the recognizers.

use std::path::Path;

/// One proposed suite.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SuiteProposal {
    pub name: String,
    pub run: String,
    pub select: Option<String>,
    pub why: String,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Proposal {
    /// Languages detected, matching skill names `prova-<language>`.
    pub languages: Vec<String>,
    /// The project's own test command, if one was found.
    pub existing: Option<String>,
    pub suites: Vec<SuiteProposal>,
    pub notes: Vec<String>,
    /// pytest-reportlog is importable here: Python suites get the native
    /// stream (`inject = ["pytest-reportlog"]`).
    pub reportlog: bool,
    /// The project's own test command runs gotestsum: its event stream can
    /// be injected (`gotestsum-json`).
    pub gotestsum: bool,
    /// The commands run through a wrapper (`./dev`, `docker compose run`):
    /// a report or stream an inject recipe writes may not be visible where
    /// the tests run.
    #[serde(default)]
    pub wrapped: bool,
    /// A nextest suite and no `slow-timeout` in the project's nextest
    /// config: `prova adopt --write` adds one (`NEXTEST_SLOW_CONFIG`), so
    /// nextest names a hung test while it runs. Its libtest JSON gives a
    /// test's start only with its result (issue #88).
    #[serde(default)]
    pub nextest_slow_timeout: bool,
}

/// `.config/nextest.toml` written by `prova adopt --write` when the project
/// has none: nextest prints `SLOW [> 5.000s] <test>` every 5 s a test runs,
/// which prova reads live as a slow test. A hung test is named after 5 s,
/// not after nextest's default 60 s.
pub const NEXTEST_SLOW_CONFIG: &str = "# Written by `prova adopt`: nextest prints SLOW for a test that runs longer than\n# the period, every period, so a hung test is named while it runs.\n[profile.default]\nslow-timeout = { period = \"5s\" }\n";

/// nextest's libtest JSON: experimental, enabled by an environment variable,
/// with the format version pinned so a change upstream cannot silently
/// change what prova reads.
const NEXTEST_JSON: &str = "NEXTEST_EXPERIMENTAL_LIBTEST_JSON=1 cargo nextest run --no-fail-fast --message-format libtest-json --message-format-version 0.1 --success-output final";
/// nextest does not run doctests (round 9: a failing doctest gave a clean
/// PASS while `make test` failed): a crate with a library runs them after.
const NEXTEST_JSON_DOC: &str = "NEXTEST_EXPERIMENTAL_LIBTEST_JSON=1 cargo nextest run --no-fail-fast --message-format libtest-json --message-format-version 0.1 --success-output final; s=$?; cargo test --doc || exit 1; exit $s";
/// The same for a workspace: every member's doctests.
const NEXTEST_JSON_DOC_WORKSPACE: &str = "NEXTEST_EXPERIMENTAL_LIBTEST_JSON=1 cargo nextest run --no-fail-fast --message-format libtest-json --message-format-version 0.1 --success-output final; s=$?; cargo test --doc --workspace || exit 1; exit $s";
const NEXTEST_JSON_SELECT: &str = "NEXTEST_EXPERIMENTAL_LIBTEST_JSON=1 cargo nextest run --no-fail-fast --message-format libtest-json --message-format-version 0.1 --success-output final {filter}";

/// `cargo nextest --version` output, if nextest is installed.
fn nextest_version(root: &Path) -> Option<String> {
    let o = std::process::Command::new("cargo")
        .args(["nextest", "--version"])
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    o.status.success().then(|| {
        let text = String::from_utf8_lossy(&o.stdout);
        text.lines().next().unwrap_or("").trim().to_owned()
    })
}

/// Version check: libtest JSON output exists from cargo-nextest 0.9.66.
fn nextest_has_libtest_json(version: &str) -> bool {
    let Some(v) = version
        .split_whitespace()
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()))
    else {
        return false;
    };
    let n: Vec<u64> = v
        .split(['.', '-', '+'])
        .take(3)
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    n.len() == 3 && (n[0], n[1], n[2]) >= (0, 9, 66)
}

struct Framework {
    language: &'static str,
    /// The framework's own command, as a `make test` recipe would call it
    /// (`cargo test`), whatever `run` became (e.g. nextest).
    base: &'static str,
    run: &'static str,
    select: &'static str,
    why: String,
}

fn read(root: &Path, f: &str) -> String {
    std::fs::read_to_string(root.join(f)).unwrap_or_default()
}

fn any_file_with_ext(root: &Path, ext: &str) -> bool {
    std::fs::read_dir(root)
        .map(|d| {
            d.flatten()
                .any(|e| e.path().extension().is_some_and(|x| x == ext))
        })
        .unwrap_or(false)
}

/// Whether the directory holds a library whose doctests run: `src/lib.rs`,
/// and no `doctest = false` in its manifest.
fn doctested_library(dir: &Path) -> bool {
    dir.join("src/lib.rs").exists()
        && !read(dir, "Cargo.toml")
            .lines()
            .any(|l| l.split_whitespace().collect::<String>() == "doctest=false")
}

/// Whether the Cargo project has a library to doctest, and whether it is a
/// workspace: a package with `src/lib.rs`, or a workspace one of whose
/// members has it (the `members` key as written, not `default-members`, or
/// a `dir/*` glob). A library with `doctest = false` has none to run.
fn rust_libraries(root: &Path) -> (bool, bool) {
    let manifest = read(root, "Cargo.toml");
    let workspace = manifest.lines().any(|l| l.trim() == "[workspace]");
    let mut lib = doctested_library(root);
    if !workspace {
        return (lib, false);
    }
    let members = manifest
        .lines()
        .position(|l| {
            l.trim_start()
                .strip_prefix("members")
                .is_some_and(|r| r.trim_start().starts_with('='))
        })
        .map(|i| manifest.lines().skip(i).collect::<Vec<_>>().join("\n"))
        .and_then(|rest| {
            rest.split_once('[')
                .and_then(|(_, r)| r.split_once(']').map(|(l, _)| l.to_owned()))
        })
        .unwrap_or_default();
    for m in members.split('"').skip(1).step_by(2) {
        match m.strip_suffix("/*") {
            Some(d) => {
                if let Ok(entries) = std::fs::read_dir(root.join(d)) {
                    lib |= entries.flatten().any(|e| doctested_library(&e.path()));
                }
            }
            None => lib |= doctested_library(&root.join(m)),
        }
    }
    (lib, true)
}

/// Installed tool versions `prova adopt` asks about (replaced in tests).
type Probe = fn(&Path) -> Option<String>;

fn detect(root: &Path, nextest: Probe) -> Vec<Framework> {
    let mut out = Vec::new();
    if root.join("Cargo.toml").exists() {
        let nextest = nextest(root);
        out.push(match nextest.as_deref().filter(|v| nextest_has_libtest_json(v)) {
            Some(v) => {
                let (lib, workspace) = rust_libraries(root);
                Framework {
                    language: "rust",
                    base: "cargo test",
                    run: match (lib, workspace) {
                        (false, _) => NEXTEST_JSON,
                        (true, false) => NEXTEST_JSON_DOC,
                        (true, true) => NEXTEST_JSON_DOC_WORKSPACE,
                    },
                    select: NEXTEST_JSON_SELECT,
                    why: format!(
                        "Cargo.toml and {v}; its libtest JSON stream is read live (native; experimental format pinned to 0.1){}",
                        if lib { "; nextest skips doctests, so `cargo test --doc` runs them after" } else { "" }
                    ),
                }
            }
            None => Framework {
                language: "rust",
            base: "cargo test",
                run: "cargo test",
                select: "cargo test -- {filter}",
                why: "Cargo.toml; libtest output is recognized live (cargo-nextest 0.9.66+ would give the native stream)".into(),
            },
        });
    }
    if root.join("go.mod").exists() {
        out.push(Framework {
            language: "go",
            base: "go test",
            run: "go test -json -count=1 ./...",
            select: "go test -json -count=1 -run {filter} ./...",
            why: "go.mod; -json gives the native event stream, -count=1 disables the test cache"
                .into(),
        });
    }
    let py = [
        "pytest.ini",
        "pyproject.toml",
        "setup.cfg",
        "tox.ini",
        "conftest.py",
    ]
    .iter()
    .any(|f| root.join(f).exists())
        || root.join("tests").join("conftest.py").exists();
    if py {
        out.push(Framework {
            language: "python",
            base: "pytest",
            run: "python3 -m pytest -v -rfE",
            select: "python3 -m pytest -v -rfE -k {filter}",
            why: "pytest config; -v lines are recognized live".into(),
        });
    }
    let pkg = read(root, "package.json");
    if pkg.contains("\"vitest\"") {
        out.push(Framework {
            language: "ts",
            base: "vitest",
            run: "npx vitest run --reporter=default --reporter=\"$PROVA_VITEST_REPORTER\"",
            select: "npx vitest run --reporter=default --reporter=\"$PROVA_VITEST_REPORTER\" -t {filter}",
            why: "vitest in package.json; prova's reporter streams every test live (native)".into(),
        });
    } else if pkg.contains("\"jest\"") {
        out.push(Framework {
            language: "ts",
            base: "jest",
            run: "npx jest --ci --verbose",
            select: "npx jest --ci --verbose -t {filter}",
            why: "jest in package.json; --verbose prints every test, which prova reads live (recognized)".into(),
        });
    }
    if root.join("pom.xml").exists() {
        out.push(Framework {
            language: "java",
            base: "mvn",
            run: "mvn -q test",
            select: "mvn -q test -Dtest={filter}",
            why: "pom.xml; surefire reports are ingested".into(),
        });
    } else if root.join("build.gradle").exists() || root.join("build.gradle.kts").exists() {
        out.push(Framework {
            language: "java",
            base: "gradle",
            run: "./gradlew test",
            select: "./gradlew test --tests {filter}",
            why: "Gradle; build/test-results are ingested".into(),
        });
    }
    if any_file_with_ext(root, "sln") || any_file_with_ext(root, "csproj") {
        out.push(Framework {
            language: "csharp",
            base: "dotnet test",
            run: "dotnet test --logger trx --logger \"console;verbosity=normal\"",
            select: "dotnet test --logger trx --logger \"console;verbosity=normal\" --filter FullyQualifiedName~{filter}",
            why: ".NET; TRX results are ingested, and the console logger prints each test as it finishes so a hang names the running test".into(),
        });
    }
    out
}

/// Recipe lines of the Makefile `test` target.
fn make_test_recipe(root: &Path) -> Vec<String> {
    for mk in ["Makefile", "makefile", "GNUmakefile"] {
        let text = read(root, mk);
        let mut lines = text.lines();
        if lines
            .by_ref()
            .any(|l| l.starts_with("test:") || l.starts_with("test :"))
        {
            return lines
                .take_while(|l| l.starts_with('\t'))
                .map(|l| l.trim().trim_start_matches('@').to_owned())
                .filter(|l| !l.is_empty())
                .collect();
        }
    }
    Vec::new()
}

/// The project's own entry point for tests, if any.
fn existing_command(root: &Path) -> Option<String> {
    for mk in ["Makefile", "makefile", "GNUmakefile"] {
        let text = read(root, mk);
        if text
            .lines()
            .any(|l| l.starts_with("test:") || l.starts_with("test :"))
        {
            return Some("make test".into());
        }
    }
    let pkg = read(root, "package.json");
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&pkg)
        && let Some(t) = v["scripts"]["test"].as_str()
        && !t.contains("no test specified")
    {
        return Some("npm test".into());
    }
    None
}

/// The steps of `npm test` besides the test runner: the other commands of
/// the `test` script (`tsc --noEmit && vitest run`) and its `pretest` and
/// `posttest` scripts. A selected run starts the runner alone.
fn npm_test_extra_steps(root: &Path, runner: &str) -> Vec<String> {
    let pkg: serde_json::Value =
        serde_json::from_str(&read(root, "package.json")).unwrap_or_default();
    let scripts = &pkg["scripts"];
    let mut steps = Vec::new();
    let mut parts = |script: &str| {
        for part in script.split("&&").flat_map(|x| x.split(';')) {
            let part = part.trim();
            if !part.is_empty() && !part.contains(runner) {
                steps.push(part.to_owned());
            }
        }
    };
    if let Some(t) = scripts["pretest"].as_str() {
        parts(t);
    }
    if let Some(t) = scripts["test"].as_str() {
        parts(t);
    }
    if let Some(t) = scripts["posttest"].as_str() {
        parts(t);
    }
    steps
}

pub fn propose(root: &Path) -> Proposal {
    let mut p = propose_with(root, nextest_version);
    p.reportlog = p.languages.iter().any(|l| l == "python") && pytest_reportlog_installed(root);
    p
}

/// Test runners and entry points a wrapper puts in front of.
const RUNNERS: &[&str] = &[
    "make",
    "pytest",
    "python",
    "python3",
    "py.test",
    "mvn",
    "mvnw",
    "gradle",
    "gradlew",
    "npm",
    "npx",
    "yarn",
    "pnpm",
    "bun",
    "cargo",
    "go",
    "gotestsum",
    "dotnet",
    "vitest",
    "jest",
    "rake",
    "bundle",
    "tox",
    "nox",
];

/// A wrapper in front of the test command, and how it takes it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Wrapper {
    pub prefix: String,
    /// The command goes as one quoted argument (`./dev "dotnet test"`, a
    /// wrapper that runs `sh -c "$*"`), not as separate words.
    pub quoted: bool,
}

fn is_runner(w: &str) -> bool {
    RUNNERS.contains(&w.rsplit('/').next().unwrap_or(w))
}

/// The wrapper in front of a test command an earlier run used (`./dev`,
/// `docker compose run web`, `nix develop -c`): everything before the first
/// word that is a test runner. None for a command that starts with its
/// runner, or with a shell, whose arguments are not a prefix.
pub fn wrapper_of(argv: &[String]) -> Option<String> {
    wrapper_form(argv).filter(|w| !w.quoted).map(|w| w.prefix)
}

/// Like `wrapper_of`, also for a wrapper given the whole command as one
/// quoted argument (`./dev "dotnet test"`: round 16, adopt dropped `./dev`).
pub fn wrapper_form(argv: &[String]) -> Option<Wrapper> {
    let name = |w: &str| w.rsplit('/').next().unwrap_or(w).to_owned();
    if let [wrapper, whole] = argv
        && whole.contains(' ')
        && !wrapper.contains(['"', '\'', '=', ' '])
        && !is_runner(wrapper)
        && !matches!(name(wrapper).as_str(), "sh" | "bash" | "zsh" | "dash")
        && whole.split_whitespace().next().is_some_and(is_runner)
    {
        return Some(Wrapper {
            prefix: wrapper.clone(),
            quoted: true,
        });
    }
    let at = argv.iter().position(|w| is_runner(w))?;
    let prefix = &argv[..at];
    let shell = |w: &String| matches!(name(w).as_str(), "sh" | "bash" | "zsh" | "dash");
    if prefix.is_empty()
        || prefix.iter().any(shell)
        || prefix.iter().any(|w| w.contains(['"', '\'', '=', ' ']))
    {
        return None;
    }
    Some(Wrapper {
        prefix: prefix.join(" "),
        quoted: false,
    })
}

/// The wrapper of a command line a suite runs with `sh -c` (a `prova.toml`
/// `run`): its words are split at spaces, a trailing quoted argument kept
/// whole.
pub fn wrapper_of_shell(cmd: &str) -> Option<Wrapper> {
    let (head, rest) = match cmd.find(['"', '\'']) {
        Some(at) => (&cmd[..at], Some(&cmd[at..])),
        None => (cmd, None),
    };
    if head.contains(['&', ';', '|', '`', '$', '\n', '=']) {
        return None;
    }
    let mut argv: Vec<String> = head.split_whitespace().map(str::to_owned).collect();
    if let Some(rest) = rest {
        let quote = rest.chars().next()?;
        let inner = rest.strip_prefix(quote)?.strip_suffix(quote)?;
        if inner.contains(quote) {
            return None;
        }
        argv.push(inner.to_owned());
    }
    wrapper_form(&argv)
}

/// Puts the project's wrapper in front of every suite's command and select
/// (round 15: adopt proposed `python3 -m pytest` on the host when the
/// project's own runs went through `./dev`).
pub fn apply_wrapper(p: &mut Proposal, wrapper: &str) {
    apply_wrapper_form(
        p,
        &Wrapper {
            prefix: wrapper.to_owned(),
            quoted: false,
        },
    );
}

/// `apply_wrapper` for either way a wrapper takes its command.
pub fn apply_wrapper_form(p: &mut Proposal, w: &Wrapper) {
    let wrapper = w.prefix.as_str();
    let quote = |cmd: &str| {
        // Inside double quotes: the quotes and backslashes of the command
        // itself are escaped; `$` stays, so `{filter}` and variables expand
        // as before. The wrapper's `sh -c "$*"` parses the quotes again.
        let escaped = cmd
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('`', "\\`");
        format!("{wrapper} \"{escaped}\"")
    };
    let wrap = |cmd: &str| {
        if cmd.starts_with(wrapper) {
            return cmd.to_owned();
        }
        // A quoted `;` would split at the wrapper's `$*`: the console
        // logger's `"console;verbosity=normal"` goes inside the quotes.
        if w.quoted || cmd.contains("\"console;") {
            return quote(cmd);
        }
        // A compound command or one that starts with variable assignments
        // cannot take a prefix as is.
        let first = cmd.split_whitespace().next().unwrap_or("");
        if cmd.contains(';') || first.contains('=') {
            cmd.to_owned()
        } else {
            format!("{wrapper} {cmd}")
        }
    };
    for s in &mut p.suites {
        s.run = wrap(&s.run);
        s.select = s.select.as_deref().map(wrap);
    }
    p.existing = p.existing.as_deref().map(wrap);
    p.wrapped = true;
    // Whether the host has pytest-reportlog says nothing about the wrapper.
    p.reportlog = false;
    p.notes.push(if w.quoted {
        format!(
            "commands run through `{wrapper}`, as your earlier runs did, with the whole command as one quoted argument; `{{filter}}` stays inside that argument, and prova passes it as one single-quoted word"
        )
    } else {
        format!(
            "commands run through `{wrapper}`, as your earlier runs did; a wrapper that re-splits its arguments (`$*`) breaks a filter with spaces: select with a substring that has none, or pass the whole command as one quoted argument"
        )
    });
}

fn pytest_reportlog_installed(root: &Path) -> bool {
    std::process::Command::new("python3")
        .args(["-c", "import pytest_reportlog"])
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Where a command in the chain from `prova.toml` to the runner throws the
/// runner's exit code away (ADR 0041: prova takes the exit code as the
/// verdict, so a swallowed failure is a pass).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Swallow {
    /// The file and the entry the line is in.
    pub place: String,
    pub line: String,
    pub shape: &'static str,
}

/// Remove quoted text, so `grep "a|b"` has no pipe.
fn unquoted(line: &str) -> String {
    let (mut out, mut quote) = (String::new(), None::<char>);
    for c in line.chars() {
        match (quote, c) {
            (None, '\'' | '"') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, c) => out.push(c),
            _ => {}
        }
    }
    out
}

/// The shapes that hide a failing exit in one line of a recipe or script.
/// `file_has_pipefail`: the file (or the Makefile's `SHELL`/`.SHELLFLAGS`)
/// sets `pipefail` itself.
fn swallow_shapes(line: &str, in_make: bool, file_has_pipefail: bool) -> Vec<&'static str> {
    let raw = line.trim().trim_start_matches('@');
    let bare = unquoted(raw);
    let mut out = Vec::new();
    if in_make && raw.starts_with('-') {
        out.push("a make recipe line starting with `-` (make ignores its exit)");
    }
    if [
        "|| true",
        "|| :",
        "|| exit 0",
        "||true",
        "|| echo",
        "|| printf",
    ]
    .iter()
    .any(|x| bare.contains(x))
    {
        out.push("`|| true` (the failure is replaced by success)");
    }
    if bare.contains("; exit 0") || bare.contains(";exit 0") {
        out.push("`; exit 0` (the command always ends in success)");
    }
    let trimmed = bare.trim_end();
    if trimmed.ends_with("; true") || trimmed.ends_with(";true") || trimmed.ends_with("; :") {
        out.push("a trailing `; true` (the command always ends in success)");
    }
    let has_pipe = bare.replace("||", "  ").replace("|&", " ").contains('|');
    if has_pipe && !file_has_pipefail && !bare.contains("pipefail") {
        out.push("a pipe without `pipefail` (the exit is the last command's, not the runner's)");
    }
    let spaced = format!(" {bare} ");
    let first = bare.split_whitespace().next().unwrap_or("");
    if matches!(first, "make" | "$(MAKE)" | "${MAKE}")
        && [
            " -k ",
            " --keep-going ",
            " -ik ",
            " -i ",
            " --ignore-errors ",
        ]
        .iter()
        .any(|f| spaced.contains(f))
    {
        out.push("`make -k` or `make -i` (make keeps going and its exit hides which step failed)");
    }
    out
}

/// The Makefile in `dir` (relative to `root`).
fn makefile_text(root: &Path, dir: &str) -> String {
    for mk in ["Makefile", "makefile", "GNUmakefile"] {
        let rel = if dir.is_empty() {
            mk.to_owned()
        } else {
            format!("{dir}/{mk}")
        };
        let text = read(root, &rel);
        if !text.is_empty() {
            return text;
        }
    }
    String::new()
}

/// Recipe lines of a Makefile target in `dir`.
fn make_recipe(root: &Path, dir: &str, target: &str) -> Vec<String> {
    let text = makefile_text(root, dir);
    let mut lines = text.lines();
    let head = format!("{target}:");
    let head_sp = format!("{target} :");
    if lines
        .by_ref()
        .any(|l| l.starts_with(&head) || l.starts_with(&head_sp))
    {
        return lines
            .take_while(|l| l.starts_with('\t'))
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect();
    }
    Vec::new()
}

/// The Makefile makes every recipe line run with pipefail (`SHELL = bash -o
/// pipefail`, `.SHELLFLAGS = -o pipefail -c`).
fn make_sets_pipefail(root: &Path, dir: &str) -> bool {
    makefile_text(root, dir).lines().any(|l| {
        let l = l.trim_start();
        (l.starts_with("SHELL") || l.starts_with(".SHELLFLAGS")) && l.contains("pipefail")
    })
}

/// `.IGNORE:` (alone, or listing the target) makes make ignore every
/// failing recipe line of it.
fn make_ignores_errors(root: &Path, dir: &str, target: &str) -> bool {
    makefile_text(root, dir).lines().any(|l| {
        let l = l.trim();
        match l.strip_prefix(".IGNORE") {
            Some(rest) => match rest.trim_start().strip_prefix(':') {
                Some(targets) => {
                    let mut t = targets.split_whitespace().peekable();
                    t.peek().is_none() || t.any(|x| x == target)
                }
                None => rest.trim().is_empty(),
            },
            None => false,
        }
    })
}

/// A relative path inside the project, never an absolute one or `..`.
fn inside(rel: &str) -> bool {
    !rel.is_empty() && !rel.starts_with('/') && !rel.split('/').any(|p| p == "..")
}

/// A file the segment runs, only where a command is: the head of the
/// segment, after `env`, `X=1` assignments, `time` or `exec`, or the script
/// given to `sh`, `bash`, `zsh`, `dash`, `.` or `source`. An argument
/// (`shellcheck lint.sh`, `python3 run.py`) never runs as a script of ours.
fn script_called(root: &Path, dir: &str, w: &[&str], i: usize) -> Option<String> {
    let mut c = 0;
    while c < w.len()
        && (matches!(w[c], "env" | "time" | "exec")
            || (w[c].contains('=') && !w[c].contains('/'))
            || (c > 0 && w[c - 1] == "env" && w[c].starts_with('-')))
    {
        c += 1;
    }
    let by_shell = w
        .get(c)
        .is_some_and(|x| matches!(*x, "sh" | "bash" | "zsh" | "dash" | "source" | "."));
    let target = if by_shell {
        (c + 1..w.len()).find(|&k| !w[k].starts_with('-'))
    } else {
        Some(c)
    };
    if target != Some(i) {
        return None;
    }
    let tok = w[i].trim_start_matches("./");
    let rel = if dir.is_empty() {
        tok.to_owned()
    } else {
        format!("{dir}/{tok}")
    };
    if !inside(tok) || !inside(&rel) || !root.join(&rel).is_file() {
        return None;
    }
    let text = read(root, &rel);
    let ok = match text.lines().next().filter(|l| l.starts_with("#!")) {
        // A shebang must name a shell: a python or node script is opaque.
        Some(l) => ["sh", "bash", "zsh", "dash"].iter().any(|sh| {
            l.split(|c: char| c == '/' || c.is_whitespace())
                .any(|t| t == *sh)
        }),
        None => by_shell || tok.ends_with(".sh"),
    };
    ok.then_some(rel)
}

/// Walk the chain from the project's test command to the runner: the
/// Makefile recipe, the npm scripts, and the scripts and targets they call
/// (three levels at most), and list every line that throws the exit away.
pub fn swallowed_exits(root: &Path, existing: &str) -> Vec<Swallow> {
    struct Item {
        place: String,
        /// Directory of the Makefile or script, relative to `root`.
        dir: String,
        lines: Vec<String>,
        in_make: bool,
        /// The make target, for `.IGNORE`.
        target: String,
        pipefail: bool,
        depth: usize,
    }
    let mut work: Vec<Item> = Vec::new();
    let words: Vec<&str> = existing.split_whitespace().collect();
    match words.as_slice() {
        ["make", target, ..] if !target.starts_with('-') => {
            work.push(Item {
                place: format!("Makefile `{target}`"),
                dir: String::new(),
                lines: make_recipe(root, "", target),
                in_make: true,
                target: (*target).to_owned(),
                pipefail: make_sets_pipefail(root, ""),
                depth: 0,
            });
        }
        ["npm" | "yarn" | "pnpm", rest @ ..] => {
            let name = match rest {
                ["run", n, ..] => (*n).to_owned(),
                [n, ..] => (*n).to_owned(),
                [] => "test".to_owned(),
            };
            let pkg: serde_json::Value =
                serde_json::from_str(&read(root, "package.json")).unwrap_or_default();
            for entry in [format!("pre{name}"), name.clone(), format!("post{name}")] {
                if let Some(t) = pkg["scripts"][&entry].as_str() {
                    work.push(Item {
                        place: format!("package.json scripts.{entry}"),
                        dir: String::new(),
                        lines: vec![t.to_owned()],
                        in_make: false,
                        target: String::new(),
                        pipefail: false,
                        depth: 0,
                    });
                }
            }
        }
        _ => {}
    }
    let mut found: Vec<Swallow> = Vec::new();
    let mut visited = std::collections::BTreeSet::new();
    while let Some(item) = work.pop() {
        if !visited.insert(item.place.clone()) {
            continue;
        }
        let pipefail = item.pipefail || item.lines.iter().any(|l| l.contains("pipefail"));
        // `.IGNORE:` makes make drop every recipe line's exit.
        if item.in_make
            && make_ignores_errors(root, &item.dir, &item.target)
            && !item.lines.is_empty()
        {
            found.push(Swallow {
                place: item.place.clone(),
                line: ".IGNORE:".to_owned(),
                shape: "`.IGNORE` (make ignores the exit of every recipe line)",
            });
        }
        for line in &item.lines {
            for shape in swallow_shapes(line, item.in_make, pipefail) {
                let s = Swallow {
                    place: item.place.clone(),
                    line: line.trim().to_owned(),
                    shape,
                };
                if !found.contains(&s) {
                    found.push(s);
                }
            }
            if item.depth >= 3 {
                continue;
            }
            // Follow what the line calls: a script, a make target.
            let bare = unquoted(line.trim().trim_start_matches(['@', '-']));
            let w: Vec<&str> = bare.split_whitespace().collect();
            // Each `&&` / `;` segment, tracking a `cd dir` between them.
            let mut cwd = item.dir.clone();
            for seg in bare.replace("&&", ";").split(';') {
                let sw: Vec<&str> = seg.split_whitespace().collect();
                if let [cd, d, ..] = sw.as_slice()
                    && *cd == "cd"
                    && inside(d)
                {
                    cwd = if cwd.is_empty() {
                        (*d).to_owned()
                    } else {
                        format!("{cwd}/{d}")
                    };
                    continue;
                }
                for i in 0..sw.len() {
                    let Some(rel) = script_called(root, &cwd, &sw, i) else {
                        continue;
                    };
                    let body: Vec<String> = read(root, &rel)
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty() && !l.starts_with('#'))
                        .map(str::to_owned)
                        .collect();
                    let dir = Path::new(&rel)
                        .parent()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if !body.is_empty() {
                        work.push(Item {
                            place: rel,
                            dir,
                            lines: body,
                            in_make: false,
                            target: String::new(),
                            pipefail: false,
                            depth: item.depth + 1,
                        });
                    }
                }
            }
            if matches!(w.first(), Some(&"make" | &"$(MAKE)" | &"${MAKE}")) {
                // `make [-C dir] target`
                let (mut dir, mut target) = (item.dir.clone(), None);
                let mut k = 1;
                while k < w.len() {
                    match w[k] {
                        "-C" | "--directory" if k + 1 < w.len() => {
                            let d = w[k + 1];
                            if inside(d) {
                                dir = if item.dir.is_empty() {
                                    d.to_owned()
                                } else {
                                    format!("{}/{d}", item.dir)
                                };
                            }
                            k += 2;
                        }
                        a if a.starts_with('-') || a.contains('=') => k += 1,
                        t => {
                            target = Some(t);
                            break;
                        }
                    }
                }
                if let Some(t) = target {
                    let lines = make_recipe(root, &dir, t);
                    if !lines.is_empty() {
                        let place = if dir.is_empty() {
                            format!("Makefile `{t}`")
                        } else {
                            format!("{dir}/Makefile `{t}`")
                        };
                        work.push(Item {
                            place,
                            pipefail: make_sets_pipefail(root, &dir),
                            dir,
                            lines,
                            in_make: true,
                            target: t.to_owned(),
                            depth: item.depth + 1,
                        });
                    }
                }
            }
        }
    }
    found
}

/// The command with what swallows its exit taken off: no `-` prefix, no
/// pipe tail, no `|| true`, no `; exit 0`, no `make -k`.
fn keeping_the_exit(line: &str) -> String {
    let mut c = line.trim().trim_start_matches(['@', '-']).trim().to_owned();
    for tail in [
        "|| true",
        "|| :",
        "|| exit 0",
        "||true",
        "|| echo",
        "|| printf",
        "; exit 0",
        ";exit 0",
        "; true",
        ";true",
    ] {
        if let Some(i) = c.find(tail) {
            c.truncate(i);
        }
    }
    // A pipe: the runner is the part before it (quoted text masked).
    let (mut masked, mut quote) = (String::new(), None::<char>);
    for ch in c.chars() {
        match (quote, ch) {
            (None, '\'' | '"') => {
                quote = Some(ch);
                masked.push('x');
            }
            (Some(q), ch) if ch == q => {
                quote = None;
                masked.push('x');
            }
            (Some(_), _) => masked.push('x'),
            (None, ch) => masked.push(ch),
        }
    }
    let b = masked.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'|' {
            if b.get(i + 1) == Some(&b'|') {
                i += 2;
                continue;
            }
            c.truncate(i);
            break;
        }
        i += 1;
    }
    c.split_whitespace()
        .filter(|w| !matches!(*w, "-k" | "--keep-going" | "-ik" | "-i" | "--ignore-errors"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn propose_with(root: &Path, nextest: Probe) -> Proposal {
    let frameworks = detect(root, nextest);
    let existing = existing_command(root);
    let mut p = Proposal {
        languages: frameworks.iter().map(|f| f.language.to_owned()).collect(),
        existing: existing.clone(),
        gotestsum: make_test_recipe(root)
            .iter()
            .any(|l| l.contains("gotestsum"))
            || read(root, "package.json").contains("gotestsum"),
        ..Proposal::default()
    };
    p.nextest_slow_timeout = frameworks
        .iter()
        .any(|f| f.run.contains("cargo nextest run"))
        && !read(root, ".config/nextest.toml").contains("slow-timeout");
    if p.nextest_slow_timeout {
        p.notes.push("nextest names a running test only when it finishes, unless it has a slow-timeout: `prova adopt --write` writes .config/nextest.toml with a 5 s period when the project has none (a hung test is then named after 5 s, not 60 s); with your own file, add `slow-timeout = { period = \"5s\" }` to its profile".into());
    }
    match (frameworks.as_slice(), &existing) {
        ([], None) => p
            .notes
            .push("no test framework or test command found; use `prova run -- <command>`".into()),
        ([], Some(cmd)) => {
            p.suites.push(SuiteProposal {
                name: "default".into(),
                run: cmd.clone(),
                select: None,
                why: "project's own test command; framework unknown, add `select` by hand".into(),
            });
        }
        ([f], _) => {
            // `make test` that only calls the framework: run the framework
            // directly at full detail (same tests), keep make as a suite.
            let recipe = make_test_recipe(root);
            // The recipe calls the framework itself (`cargo test --quiet`,
            // `python3 -m pytest -q`, `npx vitest run`, `./gradlew test`).
            let thin = existing.as_deref() == Some("make test")
                && recipe.len() == 1
                && recipe[0].contains(f.base);
            if thin {
                let quiet = recipe[0]
                    .split_whitespace()
                    .any(|w| w == "-q" || w == "--quiet");
                if quiet {
                    p.notes.push(format!(
                        "`make test` runs `{}` in quiet mode: passing tests are invisible there; the default suite runs the same tests verbosely",
                        recipe[0]
                    ));
                }
                p.suites.push(SuiteProposal {
                    name: "default".into(),
                    run: f.run.into(),
                    select: Some(f.select.into()),
                    why: format!(
                        "same tests as `make test` ({}), with per-test detail; {}",
                        recipe[0], f.why
                    ),
                });
                p.suites.push(SuiteProposal {
                    name: "make".into(),
                    run: "make test".into(),
                    select: None,
                    why: "the project's own command, as developers and CI run it".into(),
                });
            } else {
                // The project's own command, plus prova's Vitest reporter when
                // it is an npm script running vitest (round 11: `npm test`
                // alone ran blind once the reporter was injected).
                let run = match &existing {
                    Some(cmd) if f.base == "vitest" && cmd.starts_with("npm ") => {
                        format!("{cmd} -- --reporter=default --reporter=\"$PROVA_VITEST_REPORTER\"")
                    }
                    // Jest prints a line per test only with --verbose.
                    Some(cmd) if f.base == "jest" && cmd.starts_with("npm ") => {
                        format!("{cmd} -- --verbose")
                    }
                    Some(cmd) => cmd.clone(),
                    None => f.run.into(),
                };
                // Steps of the project's test script besides the runner:
                // `select` runs the runner alone, so they are skipped there.
                let skipped = if existing.as_deref() == Some("npm test") {
                    npm_test_extra_steps(root, f.base)
                } else {
                    Vec::new()
                };
                if !skipped.is_empty() {
                    p.notes.push(format!(
                        "select runs {} alone: {} from `npm test` {} not run for single tests (a failure there passes under --select)",
                        f.base,
                        skipped
                            .iter()
                            .map(|s| format!("`{s}`"))
                            .collect::<Vec<_>>()
                            .join(", "),
                        if skipped.len() == 1 { "does" } else { "do" },
                    ));
                }
                p.suites.push(SuiteProposal {
                    name: "default".into(),
                    run,
                    select: Some(f.select.into()),
                    why: match &existing {
                        Some(cmd) if f.language == "python" => format!(
                            "runs `{cmd}` as the project does; passes are seen live only if its pytest runs verbose (-v) or with pytest-reportlog (inject = [\"pytest-reportlog\"]); selection runs `{}` verbosely",
                            f.select.split(" -k").next().unwrap_or(f.select)
                        ),
                        Some(cmd) if !skipped.is_empty() => format!(
                            "runs `{cmd}` as the project does; selection via {} (select runs {} alone: `{}` does not run for single tests)",
                            f.why,
                            f.base,
                            skipped.join("`, `")
                        ),
                        Some(cmd) => {
                            format!("runs `{cmd}` as the project does; selection via {}", f.why)
                        }
                        None => f.why.clone(),
                    },
                });
            }
        }
        (many, _) => {
            if let Some(cmd) = &existing {
                p.suites.push(SuiteProposal {
                    name: "default".into(),
                    run: cmd.clone(),
                    select: None,
                    why: "project's own test command (several languages)".into(),
                });
            }
            for f in many {
                p.suites.push(SuiteProposal {
                    name: f.language.into(),
                    run: f.run.into(),
                    select: Some(f.select.into()),
                    why: f.why.clone(),
                });
            }
        }
    }
    if let Some(cmd) = &existing {
        let swallowed = swallowed_exits(root, cmd);
        for sw in &swallowed {
            p.notes.push(format!(
                "`{cmd}` swallows the exit code of the tests: {} in {}: `{}`. prova takes the exit code as the verdict, so this can hide a failing exit",
                sw.shape, sw.place, sw.line
            ));
        }
        // Suggest a suite that keeps the exit; the project's scripts are
        // not touched. The first swallowing line that holds a runner is it.
        let direct = swallowed
            .iter()
            .map(|sw| keeping_the_exit(&sw.line))
            .find(|c| c.split_whitespace().next().is_some_and(is_runner));
        // A suite that already calls the runner itself keeps the exit.
        let covered = p
            .suites
            .iter()
            .any(|s| s.name == "default" && Some(&s.run) != existing.as_ref());
        if covered && !swallowed.is_empty() {
            p.notes.push("suite `default` calls the runner directly and keeps its exit code; suite `make` (or the project's own command) swallows it, so a failure there can pass unseen".into());
        } else if let Some(run) = direct {
            p.notes.push(format!(
                "suite `direct` calls the runner without the part that swallows the exit (`{run}`): run it, or fix the line in your scripts, so a failure fails the run"
            ));
            p.suites.push(SuiteProposal {
                name: "direct".into(),
                run,
                select: None,
                why: "the runner called directly, so its exit code is the run's (the project's own command swallows it)".into(),
            });
        } else if !swallowed.is_empty() {
            p.notes.push("call the runner directly in a suite of prova.toml, or let the script end with the runner's own exit code (`prova adopt` does not edit your scripts)".into());
        }
    }
    p
}

pub fn to_toml(p: &Proposal) -> String {
    let mut s = String::from(
        "# Proposed by `prova adopt`. Verify selection with:\n#   prova adopt --verify <suite> --filter <test name>\n",
    );
    for n in &p.notes {
        s.push_str(&format!("# note: {n}\n"));
    }
    for suite in &p.suites {
        s.push_str(&format!(
            "\n# {}\n[suite.{}]\nrun = {:?}\n",
            suite.why, suite.name, suite.run
        ));
        if let Some(sel) = &suite.select {
            s.push_str(&format!("select = {sel:?}\n"));
        }
        let python = suite.run.contains("pytest")
            || (p.languages.iter().any(|l| l == "python")
                && p.existing.as_deref() == Some(suite.run.as_str()));
        // The Vitest reporter ships with prova: no install, so native it is.
        // Either command may load the reporter (round 9: `run = "npm test"`
        // with a reporter in `select` crashed without the injection).
        if suite.run.contains("PROVA_VITEST_REPORTER")
            || suite
                .select
                .as_deref()
                .is_some_and(|x| x.contains("PROVA_VITEST_REPORTER"))
        {
            s.push_str("inject = [\"vitest-stream\"]\n");
            continue;
        }
        if p.reportlog && python {
            s.push_str("# pytest-reportlog is installed: every test is read live (native)\ninject = [\"pytest-reportlog\"]\n");
            continue;
        }
        // gotestsum is already what the project runs: its own event stream
        // needs nothing installed, so it is proposed on, like the Vitest
        // reporter (round 14: left commented, the suite saw only failures).
        if p.gotestsum && p.existing.as_deref() == Some(suite.run.as_str()) {
            s.push_str(
                "# gotestsum prints only failures by default; its event stream gives every test, live, with packages\ninject = [\"gotestsum-json\"]\n# also opt-in: \"go-nocache\" (stop go replaying cached passes via GOFLAGS)\n",
            );
            continue;
        }
        // The project's own command hides detail; offer the opt-in recipe.
        if p.existing.as_deref() == Some(suite.run.as_str()) {
            for (lang, recipe, what) in [
                (
                    "python",
                    "pytest-reportlog",
                    "every test live from pytest via PYTEST_ADDOPTS (needs pytest-reportlog)",
                ),
                (
                    "python",
                    "pytest-junit",
                    "per-test results from pytest via PYTEST_ADDOPTS",
                ),
                (
                    "go",
                    "go-nocache",
                    "stop go replaying cached passes via GOFLAGS",
                ),
            ] {
                if p.languages.iter().any(|l| l == lang) {
                    s.push_str(&format!("# inject = [\"{recipe}\"]  # opt-in: {what}\n"));
                    // A report or stream is a file on the host: a command
                    // run through a wrapper or container writes it where
                    // prova cannot read it (round 17: it vanished with the
                    // container).
                    if (p.wrapped
                        || prova_core::resources::container_client(
                            &prova_core::config::shell_words(&suite.run),
                        )
                        .is_some())
                        && recipe != "go-nocache"
                    {
                        s.push_str(&format!(
                            "#   caveat: this command runs through a wrapper or container; `{recipe}` needs the variable forwarded into it (`-e PYTEST_ADDOPTS`) and the run's `inject` directory under $PROVA_HOME mounted at the same path, or the report never appears (prova warns when it does not)\n"
                        ));
                    }
                }
            }
        }
        if suite.run.contains("vitest") {
            s.push_str(
                "# every test live (native): inject = [\"vitest-stream\"] and add\n#   --reporter=default --reporter=\"$PROVA_VITEST_REPORTER\" to run and select\n",
            );
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn propose(root: &Path) -> Proposal {
        propose_with(root, |_| None)
    }

    fn dir(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("prova-adopt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (f, c) in files {
            if let Some(parent) = d.join(f).parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(d.join(f), c).unwrap();
        }
        d
    }

    #[test]
    fn wrappers_of_earlier_runs_are_kept() {
        let v = |s: &str| s.split(' ').map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(wrapper_of(&v("./dev make test")).as_deref(), Some("./dev"));
        assert_eq!(
            wrapper_of(&v("docker compose run web pytest -q")).as_deref(),
            Some("docker compose run web")
        );
        assert_eq!(
            wrapper_of(&v("nix develop -c cargo test")).as_deref(),
            Some("nix develop -c")
        );
        assert_eq!(wrapper_of(&v("make test")), None);
        assert_eq!(wrapper_of(&v("sh -c make")), None);
    }

    #[test]
    fn a_wrapper_goes_in_front_of_run_and_select() {
        let d = dir(
            "wrapped-py",
            &[
                ("pyproject.toml", "[tool.pytest.ini_options]\n"),
                ("t.py", ""),
            ],
        );
        let mut p = propose(&d);
        apply_wrapper(&mut p, "./dev");
        for s in &p.suites {
            assert!(s.run.starts_with("./dev "), "{s:?}");
            assert!(s.select.as_deref().is_none_or(|x| x.starts_with("./dev ")));
        }
        assert!(!p.reportlog);
    }

    /// Round 17: a report inject offered for a command run through a wrapper
    /// wrote the report inside the container, where prova never saw it.
    #[test]
    fn a_report_inject_through_a_wrapper_comes_with_its_caveat() {
        let mut p = propose(&dir(
            "wrapped-hint",
            &[
                ("pytest.ini", "[pytest]"),
                ("Makefile", "test: lint\n\truff .\n\tpytest -q\n"),
            ],
        ));
        assert!(!to_toml(&p).contains("caveat"));
        apply_wrapper(&mut p, "./dev");
        let t = to_toml(&p);
        assert!(
            t.contains("# inject = [\"pytest-junit\"]") && t.contains("caveat"),
            "{t}"
        );
    }

    #[test]
    fn go_project_with_makefile_keeps_make_test() {
        let p = propose(&dir(
            "go",
            &[
                ("go.mod", "module x"),
                ("Makefile", "test: vet\n\tgo vet ./...\n\tgo test ./...\n"),
            ],
        ));
        assert_eq!(p.languages, vec!["go"]);
        assert_eq!(p.suites[0].run, "make test");
        assert_eq!(
            p.suites[0].select.as_deref(),
            Some("go test -json -count=1 -run {filter} ./...")
        );
        let toml = to_toml(&p);
        let parsed: toml::Value = toml::from_str(&toml).unwrap();
        assert_eq!(
            parsed["suite"]["default"]["run"].as_str(),
            Some("make test")
        );
    }

    #[test]
    fn a_make_test_running_gotestsum_gets_its_stream_hint() {
        let p = propose(&dir(
            "gotestsum",
            &[
                ("go.mod", "module x"),
                ("Makefile", "test:\n\tgotestsum --format pkgname -- ./...\n"),
            ],
        ));
        assert!(p.gotestsum);
        assert!(
            to_toml(&p).contains("\ninject = [\"gotestsum-json\"]\n"),
            "{}",
            to_toml(&p)
        );
    }

    #[test]
    fn own_command_gets_an_opt_in_injection_hint() {
        let p = propose(&dir(
            "hint",
            &[
                ("pytest.ini", "[pytest]"),
                ("Makefile", "test: lint\n\truff .\n\tpytest -q\n"),
            ],
        ));
        let t = to_toml(&p);
        assert!(t.contains("# inject = [\"pytest-junit\"]"), "{t}");
        assert!(
            !t.contains("\ninject ="),
            "only a comment: injection stays opt-in"
        );
    }

    #[test]
    fn thin_make_wrapper_runs_the_framework_verbosely() {
        let p = propose(&dir(
            "thin",
            &[
                ("Cargo.toml", "[package]"),
                ("Makefile", "test:\n\tcargo test --quiet\n"),
            ],
        ));
        assert_eq!(p.suites[0].run, "cargo test");
        assert_eq!(p.suites[1].run, "make test");
        assert!(p.notes[0].contains("quiet"), "{:?}", p.notes);
    }

    /// Issue #88: nextest's libtest JSON shows a test only with its result, so
    /// a hung test is named by nextest's own SLOW line: adopt asks for a
    /// short slow-timeout unless the project already sets one.
    #[test]
    fn a_nextest_suite_gets_a_short_slow_timeout() {
        let d = dir("nextest-slow", &[("Cargo.toml", "[package]\nname = \"x\"")]);
        let p = propose_with(&d, |_| Some("cargo-nextest 0.9.70".into()));
        assert!(p.nextest_slow_timeout);
        assert!(
            p.notes.iter().any(|n| n.contains("slow-timeout")),
            "{:?}",
            p.notes
        );
        let own = dir(
            "nextest-slow-own",
            &[
                ("Cargo.toml", "[package]\nname = \"x\""),
                (
                    ".config/nextest.toml",
                    "[profile.default]\nslow-timeout = \"30s\"\n",
                ),
            ],
        );
        let p = propose_with(&own, |_| Some("cargo-nextest 0.9.70".into()));
        assert!(!p.nextest_slow_timeout);
        let p = propose_with(&d, |_| None);
        assert!(!p.nextest_slow_timeout);
    }

    /// Round 9: nextest skips doctests; a failing doctest gave a clean pass.
    #[test]
    fn a_rust_library_runs_its_doctests_after_nextest() {
        let d = dir(
            "doctests",
            &[
                ("Cargo.toml", "[package]\nname = \"x\""),
                ("src/lib.rs", ""),
            ],
        );
        let p = propose_with(&d, |_| Some("cargo-nextest 0.9.70".into()));
        assert_eq!(p.suites[0].run, NEXTEST_JSON_DOC);
        assert!(p.suites[0].why.contains("doctests"));
    }

    /// Round 18: a workspace dropped the doctest step of a single crate.
    #[test]
    fn a_rust_workspace_runs_its_doctests_after_nextest() {
        let d = dir(
            "ws-doctests",
            &[
                (
                    "Cargo.toml",
                    "[workspace]\nresolver = \"3\"\nmembers = [\"calc\", \"crates/*\"]\n",
                ),
                ("calc/Cargo.toml", "[package]\nname = \"calc\""),
                ("calc/src/lib.rs", ""),
                ("crates/app/Cargo.toml", "[package]\nname = \"app\""),
                ("crates/app/src/main.rs", ""),
            ],
        );
        let p = propose_with(&d, |_| Some("cargo-nextest 0.9.70".into()));
        assert!(
            p.suites[0]
                .run
                .ends_with("cargo test --doc --workspace || exit 1; exit $s"),
            "{}",
            p.suites[0].run
        );
        // Binaries only: nothing to doctest, and `cargo test --doc` would fail.
        let d = dir(
            "ws-bins",
            &[
                ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
                ("crates/app/Cargo.toml", "[package]\nname = \"app\""),
                ("crates/app/src/main.rs", ""),
            ],
        );
        let p = propose_with(&d, |_| Some("cargo-nextest 0.9.70".into()));
        assert_eq!(p.suites[0].run, NEXTEST_JSON);
        // `default-members` is not `members`; a library with
        // `doctest = false` has nothing to run.
        let d = dir(
            "ws-nodoc",
            &[
                (
                    "Cargo.toml",
                    "[workspace]\ndefault-members = [\"lib\"]\nmembers = [\"app\", \"lib\"]\n",
                ),
                ("app/Cargo.toml", "[package]\nname = \"app\""),
                ("app/src/main.rs", ""),
                (
                    "lib/Cargo.toml",
                    "[package]\nname = \"lib\"\n[lib]\ndoctest = false\n",
                ),
                ("lib/src/lib.rs", ""),
            ],
        );
        let p = propose_with(&d, |_| Some("cargo-nextest 0.9.70".into()));
        assert_eq!(p.suites[0].run, NEXTEST_JSON, "no doctest step");
        let d = dir(
            "ws-default-members",
            &[
                (
                    "Cargo.toml",
                    "[workspace]\ndefault-members = [\"lib\"]\nmembers = [\"app\"]\n",
                ),
                ("app/Cargo.toml", "[package]\nname = \"app\""),
                ("app/src/main.rs", ""),
                ("lib/Cargo.toml", "[package]\nname = \"lib\""),
                ("lib/src/lib.rs", ""),
            ],
        );
        let p = propose_with(&d, |_| Some("cargo-nextest 0.9.70".into()));
        assert_eq!(
            p.suites[0].run, NEXTEST_JSON,
            "default-members is not members"
        );
    }

    /// Round 9: a suite whose `select` loads prova's Vitest reporter must get
    /// the injection, even when `run` is the project's own `npm test`.
    #[test]
    fn a_vitest_select_with_the_reporter_gets_the_injection() {
        let t = to_toml(&propose(&dir(
            "vitest-select",
            &[(
                "package.json",
                r#"{"scripts":{"test":"vitest run"},"devDependencies":{"vitest":"3"}}"#,
            )],
        )));
        for block in t.split("[suite.").skip(1) {
            if block.contains("PROVA_VITEST_REPORTER")
                && !block
                    .lines()
                    .any(|l| l.starts_with('#') && l.contains("PROVA_VITEST_REPORTER"))
            {
                assert!(block.contains("\ninject = [\"vitest-stream\"]"), "{block}");
            }
        }
    }

    #[test]
    fn rust_gets_the_native_nextest_stream_when_nextest_is_new_enough() {
        let d = dir("nextest", &[("Cargo.toml", "[package]\nname = \"x\"")]);
        let p = propose_with(&d, |_| Some("cargo-nextest 0.9.70".into()));
        assert_eq!(p.suites[0].run, NEXTEST_JSON);
        assert!(
            p.suites[0]
                .select
                .as_deref()
                .unwrap()
                .ends_with(" {filter}")
        );
        let old = propose_with(&d, |_| Some("cargo-nextest 0.9.60".into()));
        assert_eq!(old.suites[0].run, "cargo test");
    }

    /// Regression (usability round 3): with nextest installed, a `make test`
    /// that only runs `cargo test --quiet` was no longer seen as a thin
    /// wrapper, and adopt proposed the quiet `make test` as the default.
    #[test]
    fn thin_make_wrapper_is_seen_through_when_nextest_is_installed() {
        let d = dir(
            "thin-nextest",
            &[
                ("Cargo.toml", "[package]\nname = \"x\""),
                ("Makefile", "test:\n\tcargo test --quiet\n"),
            ],
        );
        let p = propose_with(&d, |_| Some("cargo-nextest 0.9.70".into()));
        assert_eq!(p.suites[0].name, "default");
        assert_eq!(p.suites[0].run, NEXTEST_JSON);
        assert_eq!(p.suites[1].run, "make test");
    }

    #[test]
    fn notes_are_written_and_reportlog_is_used_when_installed() {
        let mut p = propose(&dir(
            "reportlog",
            &[
                ("pytest.ini", "[pytest]"),
                ("Makefile", "test:\n\tpython3 -m pytest -q\n"),
            ],
        ));
        p.reportlog = true;
        let t = to_toml(&p);
        assert!(t.contains("# note: `make test` runs"), "{t}");
        assert_eq!(
            t.matches("\ninject = [\"pytest-reportlog\"]").count(),
            2,
            "{t}"
        );
    }

    #[test]
    fn nextest_libtest_json_needs_0_9_66() {
        assert!(nextest_has_libtest_json(
            "cargo-nextest 0.9.66 (abc 2023-12-10)"
        ));
        assert!(nextest_has_libtest_json("cargo-nextest 0.9.104"));
        assert!(nextest_has_libtest_json("cargo-nextest 1.0.0-rc.1"));
        assert!(!nextest_has_libtest_json("cargo-nextest 0.9.65"));
        assert!(!nextest_has_libtest_json("cargo-nextest"));
    }

    #[test]
    fn vitest_suite_points_to_the_stream_recipe() {
        let t = to_toml(&propose(&dir(
            "vitest-hint",
            &[("package.json", r#"{"devDependencies":{"vitest":"3"}}"#)],
        )));
        assert!(t.contains("inject = [\"vitest-stream\"]"), "{t}");
        // Round 7: native by default, not a hint to edit by hand.
        assert!(
            t.contains("\ninject = [\"vitest-stream\"]") && t.contains("$PROVA_VITEST_REPORTER"),
            "{t}"
        );
    }

    /// #92: Jest prints a line per test only with --verbose, which prova
    /// reads live; the proposal asks for it, also behind `npm test`.
    #[test]
    fn jest_suite_runs_verbose() {
        let p = propose(&dir(
            "jest-verbose",
            &[("package.json", r#"{"devDependencies":{"jest":"29"}}"#)],
        ));
        assert!(p.suites[0].run.contains("--verbose"), "{:?}", p.suites[0]);
        assert!(
            p.suites[0]
                .select
                .as_deref()
                .is_some_and(|s| s.contains("--verbose")),
            "{:?}",
            p.suites[0]
        );
        let p = propose(&dir(
            "jest-npm",
            &[(
                "package.json",
                r#"{"scripts":{"test":"jest"},"devDependencies":{"jest":"29"}}"#,
            )],
        ));
        assert_eq!(
            p.suites[0].run, "npm test -- --verbose",
            "{:?}",
            p.suites[0]
        );
    }

    #[test]
    fn unknown_framework_still_gets_a_suite() {
        let p = propose(&dir("make", &[("Makefile", "test:\n\t./run-tests.sh\n")]));
        assert_eq!(p.suites[0].run, "make test");
        assert!(p.suites[0].select.is_none());
        let none = propose(&dir("empty", &[]));
        assert!(none.suites.is_empty() && !none.notes.is_empty());
    }

    #[test]
    fn polyglot_gets_one_suite_per_language() {
        let p = propose(&dir(
            "poly",
            &[
                ("Cargo.toml", "[package]"),
                ("pytest.ini", "[pytest]"),
                (
                    "package.json",
                    r#"{"scripts":{"test":"vitest"},"devDependencies":{"vitest":"1"}}"#,
                ),
            ],
        ));
        let names: Vec<&str> = p.suites.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["default", "rust", "python", "ts"]);
    }

    fn argv(s: &[&str]) -> Vec<String> {
        s.iter().map(|w| (*w).to_owned()).collect()
    }

    /// Round 16: `./dev "dotnet test"` (the whole command as one argument)
    /// was no wrapper: adopt proposed the bare command.
    #[test]
    fn a_wrapper_given_the_whole_command_quoted_is_kept() {
        let w = wrapper_form(&argv(&["./dev", "dotnet test"])).unwrap();
        assert_eq!((w.prefix.as_str(), w.quoted), ("./dev", true));
        let w = wrapper_form(&argv(&["./dev", "mvn -q test"])).unwrap();
        assert!(w.quoted);
        assert_eq!(wrapper_form(&argv(&["./dev", "echo hi there"])), None);
        assert_eq!(wrapper_form(&argv(&["make", "test"])), None);
        let w = wrapper_of_shell("./dev 'mvn -q test'").unwrap();
        assert_eq!((w.prefix.as_str(), w.quoted), ("./dev", true));
        let w = wrapper_of_shell("./dev make test").unwrap();
        assert!(!w.quoted);
        assert_eq!(wrapper_of_shell("cd x && make test"), None);
        assert_eq!(wrapper_of_shell("FOO=1 cargo test"), None);
    }

    /// Round 18 review: a script that execs its words (`exec "$@"`) keeps
    /// them; only a wrapper the user ran with one quoted argument gets the
    /// quoted select.
    #[test]
    fn only_a_wrapper_invoked_quoted_gets_a_quoted_select() {
        let d = dir("py-script-wrap", &[("pytest.ini", "[pytest]")]);
        let mut p = propose(&d);
        apply_wrapper(&mut p, "./dev");
        let sel = p.suites[0].select.as_deref().unwrap();
        assert_eq!(sel, "./dev python3 -m pytest -v -rfE -k {filter}");
        let mut p = propose(&d);
        apply_wrapper_form(
            &mut p,
            &Wrapper {
                prefix: "./dev".into(),
                quoted: true,
            },
        );
        let sel = p.suites[0].select.as_deref().unwrap();
        assert_eq!(sel, "./dev \"python3 -m pytest -v -rfE -k {filter}\"");
    }

    #[test]
    fn a_quoted_wrapper_wraps_the_whole_command_and_keeps_the_console_logger_whole() {
        let d = dir("csharp-wrap", &[("App.sln", "")]);
        let mut p = propose(&d);
        apply_wrapper_form(
            &mut p,
            &Wrapper {
                prefix: "./dev".into(),
                quoted: true,
            },
        );
        let run = &p.suites[0].run;
        assert!(
            run.starts_with(
                "./dev \"dotnet test --logger trx --logger \\\"console;verbosity=normal\\\"\""
            ),
            "{run}"
        );
        let sel = p.suites[0].select.as_deref().unwrap();
        assert!(sel.ends_with("FullyQualifiedName~{filter}\""), "{sel}");
        // An unquoted wrapper must not split the logger at its `;` either.
        let mut p = propose(&d);
        apply_wrapper(&mut p, "./dev");
        assert!(
            p.suites[0].run.starts_with("./dev \"dotnet test"),
            "{:?}",
            p.suites[0].run
        );
    }

    /// Round 16: the console logger shows each test as it finishes, so a
    /// hang names the running test.
    #[test]
    fn dotnet_is_proposed_with_the_console_logger() {
        let d = dir("csharp-console", &[("App.sln", "")]);
        let p = propose(&d);
        assert!(p.suites[0].run.contains("console;verbosity=normal"));
        assert!(p.suites[0].run.contains("--logger trx"));
    }

    /// Round 16 (coordinator): `tsc --noEmit && vitest run` as `npm test`;
    /// `select` runs vitest alone.
    #[test]
    fn select_that_skips_steps_of_the_test_script_says_so() {
        let d = dir(
            "npm-steps",
            &[(
                "package.json",
                r#"{"scripts":{"test":"tsc --noEmit && vitest run"},"devDependencies":{"vitest":"1"}}"#,
            )],
        );
        let p = propose(&d);
        let note = p.notes.join("\n");
        assert!(
            note.contains("select runs vitest alone") && note.contains("`tsc --noEmit`"),
            "{note}"
        );
        let toml = to_toml(&p);
        assert!(toml.contains("select runs vitest alone"), "{toml}");
        // A plain script says nothing.
        let d = dir(
            "npm-plain",
            &[(
                "package.json",
                r#"{"scripts":{"test":"vitest run"},"devDependencies":{"vitest":"1"}}"#,
            )],
        );
        assert!(!propose(&d).notes.join("\n").contains("alone"));
    }

    /// Round 16: the comment claimed `-v` lines for a command that is not
    /// verbose.
    #[test]
    fn the_project_command_is_not_claimed_verbose() {
        let d = dir(
            "py-quiet",
            &[
                ("pytest.ini", "[pytest]\n"),
                ("Makefile", "test:\n\tpytest -q\n\tflake8\n"),
            ],
        );
        let p = propose(&d);
        let why = &p.suites[0].why;
        assert!(
            why.contains("only if its pytest runs verbose")
                && !why.contains("-v lines are recognized"),
            "{why}"
        );
    }
}

/// ADR 0041: prova takes the exit code as the verdict, so adopt names every
/// place in the chain from `make test` or `npm test` to the runner that
/// swallows it. Table-driven: each row is one shape, with the clean rows
/// that must stay quiet.
#[cfg(test)]
mod swallow_tests {
    use super::*;

    fn dir(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("prova-swallow-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (f, c) in files {
            if let Some(parent) = d.join(f).parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(d.join(f), c).unwrap();
        }
        d
    }

    #[test]
    fn every_shape_that_swallows_the_exit_is_named_and_clean_lines_are_quiet() {
        // (name, Makefile recipe line, shape the note must name, run of `direct`)
        let rows: &[(&str, &str, Option<&str>, Option<&str>)] = &[
            (
                "pipe",
                "go test ./... | tee out.txt",
                Some("a pipe without `pipefail`"),
                Some("go test ./..."),
            ),
            (
                "or_true",
                "cargo test || true",
                Some("`|| true`"),
                Some("cargo test"),
            ),
            (
                "or_colon",
                "pytest -q || :",
                Some("`|| true`"),
                Some("pytest -q"),
            ),
            (
                "dash",
                "-go test ./...",
                Some("starting with `-`"),
                Some("go test ./..."),
            ),
            (
                "exit0",
                "pytest; exit 0",
                Some("`; exit 0`"),
                Some("pytest"),
            ),
            (
                "keep_going",
                "make -k check",
                Some("`make -k`"),
                Some("make check"),
            ),
            // Shell control flow is not read (docs/scope.md): clean.
            (
                "if_is_out_of_scope",
                "if pytest; then echo ok; fi",
                None,
                None,
            ),
            (
                "if_else_exit_is_clean",
                "if pytest; then echo ok; else exit 1; fi",
                None,
                None,
            ),
            (
                "if_not_exit_is_clean",
                "if ! pytest; then exit 1; fi",
                None,
                None,
            ),
            (
                "or_echo",
                "pytest || echo failed",
                Some("`|| true`"),
                Some("pytest"),
            ),
            (
                "semicolon_true",
                "pytest; true",
                Some("trailing `; true`"),
                Some("pytest"),
            ),
            (
                "make_i",
                "make -i check",
                Some("`make -i`"),
                Some("make check"),
            ),
            ("clean_plain", "cargo test", None, None),
            ("clean_redirect", "go test ./... 2>&1", None, None),
            (
                "clean_quoted_pipe",
                "grep \"a|b\" log; cargo test",
                None,
                None,
            ),
            (
                "clean_pipefail",
                "set -o pipefail; go test ./... | tee out.txt",
                None,
                None,
            ),
            ("clean_or_other", "cargo test || exit 1", None, None),
        ];
        for (name, line, shape, direct) in rows {
            let d = dir(name, &[("Makefile", &format!("test:\n\t{line}\n"))]);
            let found = swallowed_exits(&d, "make test");
            match shape {
                Some(shape) => {
                    assert!(
                        found.iter().any(|s| s.shape.contains(shape)),
                        "{name}: {found:?}"
                    );
                }
                None => assert!(found.is_empty(), "{name}: {found:?}"),
            }
            let p = propose(&d);
            let proposed = p.suites.iter().find(|s| s.name == "direct");
            match direct {
                Some(run) => assert_eq!(
                    proposed.map(|s| s.run.as_str()),
                    Some(*run),
                    "{name}: {p:?}"
                ),
                None => assert!(proposed.is_none(), "{name}: {p:?}"),
            }
            if shape.is_some() {
                assert!(
                    p.notes
                        .iter()
                        .any(|n| n.contains("takes the exit code as the verdict")),
                    "{name}: {:?}",
                    p.notes
                );
            }
        }
    }

    #[test]
    fn the_chain_is_followed_into_scripts_make_targets_and_npm_scripts() {
        let d = dir(
            "chain",
            &[
                ("Makefile", "test:\n\t./scripts/test.sh\n"),
                (
                    "scripts/test.sh",
                    "#!/bin/sh\n# runs everything\npytest tests | tee report.txt\n",
                ),
            ],
        );
        let found = swallowed_exits(&d, "make test");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].place, "scripts/test.sh");

        let d = dir(
            "chain-make",
            &[("Makefile", "test:\n\tmake unit\n\nunit:\n\t-pytest\n")],
        );
        let found = swallowed_exits(&d, "make test");
        assert!(
            found
                .iter()
                .any(|s| s.place == "Makefile `unit`" && s.shape.contains("`-`")),
            "{found:?}"
        );

        let d = dir(
            "chain-npm",
            &[(
                "package.json",
                "{\"scripts\":{\"test\":\"jest | tee out.txt\",\"posttest\":\"node report.js || true\"}}",
            )],
        );
        let found = swallowed_exits(&d, "npm test");
        assert_eq!(found.len(), 2, "{found:?}");
    }

    /// The chain is followed through `$(MAKE)`, `make -C dir`, scripts with no
    /// extension (by shebang) and multi-line `if` blocks; a Makefile that sets
    /// pipefail is not flagged. (name, files, command, (place, shape) found.)
    #[test]
    fn the_chain_table_follows_what_a_line_calls_and_spares_pipefail_makefiles() {
        type Row<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [(&'a str, &'a str)]);
        let rows: &[Row] = &[
            (
                "dollar_make",
                &[(
                    "Makefile",
                    "test:\n\t$(MAKE) unit\n\nunit:\n\tpytest | tee o\n",
                )],
                &[("Makefile `unit`", "a pipe without")],
            ),
            (
                "make_dash_c",
                &[
                    ("Makefile", "test:\n\tmake -C sub check\n"),
                    ("sub/Makefile", "check:\n\t-go test ./...\n"),
                ],
                &[("sub/Makefile `check`", "starting with `-`")],
            ),
            (
                "ignore_special_target",
                &[("Makefile", ".IGNORE:\n\ntest:\n\tpytest\n")],
                &[("Makefile `test`", "`.IGNORE`")],
            ),
            (
                "shell_flags_pipefail_is_clean",
                &[(
                    "Makefile",
                    ".SHELLFLAGS = -o pipefail -c\nSHELL = bash\n\ntest:\n\tpytest | tee o\n",
                )],
                &[],
            ),
            (
                "shell_var_pipefail_is_clean",
                &[(
                    "Makefile",
                    "SHELL = bash -o pipefail\n\ntest:\n\tgo test ./... | tee o\n",
                )],
                &[],
            ),
            (
                "extensionless_script_by_shebang",
                &[
                    ("Makefile", "test:\n\t./bin/check\n"),
                    ("bin/check", "#!/bin/sh\npytest | tee o\n"),
                ],
                &[("bin/check", "a pipe without")],
            ),
            (
                "not_a_script_without_a_shebang",
                &[
                    ("Makefile", "test:\n\t./data\n"),
                    ("data", "pytest | tee o\n"),
                ],
                &[],
            ),
            (
                "multi_line_if_is_out_of_scope",
                &[
                    ("Makefile", "test:\n\tsh run.sh\n"),
                    (
                        "run.sh",
                        "set -e\nif pytest\nthen\n  echo ok\nelse\n  echo bad\nfi\n",
                    ),
                ],
                &[],
            ),
            (
                "ignore_with_this_target",
                &[("Makefile", ".IGNORE: test\n\ntest:\n\tpytest\n")],
                &[("Makefile `test`", "`.IGNORE`")],
            ),
            (
                "ignore_for_another_target_is_clean",
                &[("Makefile", ".IGNORE: clean\n\ntest:\n\tpytest\n")],
                &[],
            ),
            (
                "script_after_cd_and",
                &[
                    ("Makefile", "test:\n\tcd t && ./run.sh\n"),
                    ("t/run.sh", "#!/bin/sh\npytest | tee o\n"),
                ],
                &[("t/run.sh", "a pipe without")],
            ),
            (
                "script_after_env",
                &[
                    ("Makefile", "test:\n\tenv X=1 ./run.sh\n"),
                    ("run.sh", "#!/bin/sh\npytest | tee o\n"),
                ],
                &[("run.sh", "a pipe without")],
            ),
            (
                "script_after_time",
                &[
                    ("Makefile", "test:\n\ttime ./run.sh\n"),
                    ("run.sh", "#!/bin/sh\npytest | tee o\n"),
                ],
                &[("run.sh", "a pipe without")],
            ),
            (
                "interpreter_script_is_opaque",
                &[
                    ("Makefile", "test:\n\tpython3 scripts/run_tests.py\n"),
                    (
                        "scripts/run_tests.py",
                        "#!/usr/bin/env python3\ndef f(x: int | None):\n    pass\n",
                    ),
                ],
                &[],
            ),
            (
                "python_shebang_script_is_opaque",
                &[
                    ("Makefile", "test:\n\t./scripts/run_tests.py\n"),
                    (
                        "scripts/run_tests.py",
                        "#!/usr/bin/env python3\ndef f(x: int | None):\n    pass\n",
                    ),
                ],
                &[],
            ),
            (
                "argument_is_not_run",
                &[
                    ("Makefile", "test:\n\tshellcheck lint.sh && pytest\n"),
                    ("lint.sh", "#!/bin/sh\nfoo | bar\n"),
                ],
                &[],
            ),
            (
                "script_with_its_own_pipefail_is_clean",
                &[
                    ("Makefile", "test:\n\tsh run.sh\n"),
                    ("run.sh", "set -o pipefail\npytest | tee o\n"),
                ],
                &[],
            ),
        ];
        for (name, files, want) in rows {
            let d = dir(name, files);
            let found = swallowed_exits(&d, "make test");
            for (place, shape) in *want {
                assert!(
                    found
                        .iter()
                        .any(|s| s.place == *place && s.shape.contains(shape)),
                    "{name}: wanted {place} / {shape}, found {found:?}"
                );
            }
            assert_eq!(found.len(), want.len(), "{name}: {found:?}");
        }
    }

    #[test]
    fn a_project_without_a_test_command_has_nothing_to_swallow() {
        let d = dir("none", &[]);
        assert!(propose(&d).notes.iter().all(|n| !n.contains("swallows")));
    }
}
