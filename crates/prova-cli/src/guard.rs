//! `prova guard` (ADR 0039 §7): a Claude Code PreToolUse hook for Bash.
//! Blocks prova's output piped into another command, direct reads of the
//! store, and a `prova.toml` suite's command run without prova. Each block
//! says which prova command gives the answer.
//!
//! It reads shell code the way the shell groups it (lists, pipelines,
//! groups, substitutions, heredocs, comments), not the way a person would
//! write it on purpose to slip past: code inside quotes is not read, except
//! the script of `sh -c` / `bash -c`.

use prova_core::config::shell_words;

/// Why a command is blocked, with what to run instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Piped,
    Store,
    Suite { suite: String, key: String },
}

impl Block {
    pub fn message(&self) -> String {
        match self {
            Block::Piped => "\
Blocked by prova guard: prova's output is piped into another command.
Read it whole: it is compact, failures first, and ends with warnings and the
`next:` command. Filtering or scripting over it drops them. Ask prova instead:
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
        let starts =
            |w: &[String]| w.len() >= self.words.len() && w[..self.words.len()] == self.words;
        // As typed, or with options left out (`make -j4 test`).
        let plain: Vec<String> = std::iter::once(words[0].clone())
            .chain(words[1..].iter().filter(|w| !is_option(w)).cloned())
            .collect();
        if self.exact {
            return plain == self.words;
        }
        starts(words) || starts(&plain)
    }
}

/// The verdict on one Bash command; `suites` are (name, key).
pub fn check(command: &str, suites: &[(String, Key)]) -> Option<Block> {
    check_depth(command, suites, 0)
}

fn check_depth(command: &str, suites: &[(String, Key)], depth: usize) -> Option<Block> {
    for pipeline in parse(command) {
        let last = pipeline.stages.len().saturating_sub(1);
        for (i, stage) in pipeline.stages.iter().enumerate() {
            let words = program_words(&stage.text);
            let prova = is_prova(&words);
            // Anything but the last stage carrying prova's output: filtered.
            // (`prova completions bash | sudo tee ...` is an install.)
            if i < last && (stage.holds_prova || prova && !prints_a_file(&words)) {
                return Some(Block::Piped);
            }
            let Some(program) = words.first() else {
                continue;
            };
            if prova {
                continue;
            }
            // `sh -c '...'`: the script is code too.
            if depth < 4
                && matches!(base(program), "sh" | "bash" | "zsh" | "dash")
                && let Some(script) = words
                    .iter()
                    .position(|w| w == "-c")
                    .and_then(|i| words.get(i + 1))
                && let Some(b) = check_depth(script, suites, depth + 1)
            {
                return Some(b);
            }
            if STORE_READERS.contains(&base(program))
                && (words.iter().any(|w| w.contains("prova.db"))
                    || pipeline.heredoc.contains("prova.db"))
            {
                return Some(Block::Store);
            }
            for (suite, key) in suites {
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

/// prova subcommands whose output is meant for another program.
fn prints_a_file(words: &[String]) -> bool {
    matches!(
        words.get(1).map(String::as_str),
        Some("completions" | "--version" | "-V" | "--help" | "-h" | "help")
    )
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
    let prog = words[0].as_str();
    let args: Vec<&String> = words[1..].iter().filter(|w| !is_option(w)).collect();
    let key = |words: Vec<String>, exact: bool| Key { words, exact };
    if MULTI.contains(&prog) || matches!(prog, "npx" | "pnpx" | "bunx") {
        return match args.first() {
            // `make` alone: only `make` alone is the suite.
            None => key(vec![prog.to_owned()], true),
            Some(a) if RUNS_NEXT.contains(&a.as_str()) => key(
                std::iter::once(prog.to_owned())
                    .chain(args.iter().take(2).map(|s| s.to_string()))
                    .collect(),
                false,
            ),
            Some(a) => key(vec![prog.to_owned(), a.to_string()], false),
        };
    }
    if RUNNERS.contains(&base(prog)) {
        return key(vec![prog.to_owned()], false);
    }
    if matches!(base(prog), "sh" | "bash" | "zsh" | "dash")
        && let Some(i) = words.iter().position(|w| w == "-c")
    {
        return match words.get(i + 1) {
            Some(script) if depth < 4 => suite_key_depth(script, depth + 1),
            _ => none,
        };
    }
    if matches!(base(prog), "python" | "python3")
        && let Some(i) = words.iter().position(|w| w == "-m")
    {
        return match words.get(i + 1) {
            Some(m) => key(vec![prog.to_owned(), "-m".into(), m.clone()], false),
            None => none,
        };
    }
    if matches!(
        base(prog),
        "python" | "python3" | "sh" | "bash" | "zsh" | "dash" | "node"
    ) {
        // The script, not the interpreter's flags (`python -u run.py`).
        return match args.first() {
            Some(script) => key(vec![prog.to_owned(), script.to_string()], false),
            None => none,
        };
    }
    if matches!(prog, "uv" | "poetry" | "pipenv" | "pdm" | "hatch")
        && args.first().is_some_and(|a| a.as_str() == "run")
    {
        return key(
            std::iter::once(prog.to_owned())
                .chain(args.iter().take(2).map(|s| s.to_string()))
                .collect(),
            false,
        );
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
    let mut words: Vec<String> = shell_words(stage)
        .into_iter()
        .filter(|w| !is_redirection(w))
        .collect();
    loop {
        let Some(first) = words.first() else {
            return words;
        };
        let skip = if is_assignment(first) {
            1
        } else {
            match base(first) {
                "do" | "then" | "else" | "elif" | "if" | "while" | "until" | "!" => 1,
                "sudo" | "time" | "nice" | "nohup" | "command" | "exec" | "builtin" => {
                    1 + words[1..].iter().take_while(|w| w.starts_with('-')).count()
                }
                "env" => {
                    1 + words[1..]
                        .iter()
                        .take_while(|w| w.starts_with('-') || is_assignment(w))
                        .count()
                }
                // `timeout [-s SIG] 60 cmd`: options, then the duration.
                "timeout" | "stdbuf" => {
                    let opts = words[1..].iter().take_while(|w| w.starts_with('-')).count();
                    1 + opts + usize::from(base(first) == "timeout")
                }
                _ => return words,
            }
        };
        words.drain(..skip.min(words.len()));
    }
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
}

#[derive(Debug, Default)]
struct Pipeline {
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
    Parser {
        chars: &chars,
        out: &mut out,
    }
    .list(&mut i, None);
    out
}

struct Parser<'a> {
    chars: &'a [char],
    out: &'a mut Vec<Pipeline>,
}

impl Parser<'_> {
    /// Reads a list until `until` (`)`, `}` or a backquote) or the end;
    /// returns whether any command in it runs prova.
    fn list(&mut self, i: &mut usize, until: Option<char>) -> bool {
        let c = self.chars;
        let mut pipeline = Pipeline::default();
        let mut stage = Stage::default();
        let mut pending: Vec<String> = Vec::new();
        let mut any_prova = false;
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
                if pipeline
                    .stages
                    .iter()
                    .any(|s| s.holds_prova || is_prova(&program_words(&s.text)))
                {
                    any_prova = true;
                }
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
                    self.list(i, Some(')'));
                    stage.text.push_str("SUBST");
                    continue;
                }
                '`' => {
                    *i += 1;
                    self.list(i, Some('`'));
                    stage.text.push_str("SUBST");
                    continue;
                }
                '<' | '>' if next == Some('(') => {
                    // Process substitution: its output is this stage's input.
                    *i += 2;
                    stage.holds_prova |= self.list(i, Some(')'));
                    stage.text.push_str(" SUBST ");
                    continue;
                }
                '(' if stage.text.trim().is_empty() => {
                    *i += 1;
                    stage.holds_prova |= self.list(i, Some(')'));
                    stage.text.push_str("GROUP ");
                    continue;
                }
                '{' if stage.text.trim().is_empty() && next.is_some_and(char::is_whitespace) => {
                    *i += 1;
                    stage.holds_prova |= self.list(i, Some('}'));
                    stage.text.push_str("GROUP ");
                    continue;
                }
                '<' if next == Some('<') && c.get(*i + 2) != Some(&'<') => {
                    *i += 2;
                    while *i < c.len() && matches!(c[*i], '-' | '~' | ' ' | '\t') {
                        *i += 1;
                    }
                    while *i < c.len() && matches!(c[*i], '\'' | '"' | '\\') {
                        *i += 1;
                    }
                    let mut tag = String::new();
                    while *i < c.len() && (c[*i].is_ascii_alphanumeric() || c[*i] == '_') {
                        tag.push(c[*i]);
                        *i += 1;
                    }
                    while *i < c.len() && matches!(c[*i], '\'' | '"') {
                        *i += 1;
                    }
                    if !tag.is_empty() {
                        pending.push(tag);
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
                    for tag in pending.drain(..) {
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
                            pipeline.heredoc.push_str(&line);
                            pipeline.heredoc.push('\n');
                        }
                    }
                    finish_pipeline!();
                    continue;
                }
                // Lists end a pipeline; so does a stray closer.
                '&' | ';' | ')' | '}' | '(' | '{' if ch != '}' || at_word_start(&stage) => {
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
    use super::{Block, Key, check, suite_key};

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
        assert_eq!(k("cd api && uv run pytest -q"), "uv run pytest");
        assert_eq!(k("pytest -q tests"), "pytest");
        assert_eq!(k("python -m pytest -x"), "python -m pytest");
        assert_eq!(k("python -u run_tests.py"), "python run_tests.py");
        assert_eq!(k("npm ci && npm test"), "npm test");
        assert_eq!(k("npm run test"), "npm run test");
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
        ok("prova run unit >/dev/null 2>&1 || echo failed");
        ok("echo x | prova exp new e -- ./w.sh");
        ok("git commit -m 'use prova status | grep'");
        ok("git commit -F - <<'EOF'\nprova exp status e | grep x\ngo test ./...\nEOF\n");
        ok("prova exp export e --output ev.json");
        ok("prova status r # | grep");
        ok("prova completions bash | sudo tee /etc/bash_completion.d/prova");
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

    #[test]
    fn every_block_names_what_to_run_instead() {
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
