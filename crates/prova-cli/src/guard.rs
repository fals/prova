//! `prova guard` (ADR 0039 §7): a Claude Code PreToolUse hook for Bash.
//! Blocks prova's output piped into another command, direct reads of the
//! store, and a `prova.toml` suite's command run without prova. Each block
//! says which prova command gives the answer.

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

/// The verdict on one Bash command; `suites` are (name, key words).
pub fn check(command: &str, suites: &[(String, Vec<String>)]) -> Option<Block> {
    let code = without_heredoc_bodies(command);
    for pipeline in pipelines(&code) {
        let stages: Vec<Vec<String>> = pipeline.iter().map(|s| program_words(s)).collect();
        // Anything but the last stage being prova: its output is filtered.
        if stages.len() > 1 && stages[..stages.len() - 1].iter().any(|w| is_prova(w)) {
            return Some(Block::Piped);
        }
        for words in &stages {
            let Some(program) = words.first() else {
                continue;
            };
            if is_prova(words) {
                continue;
            }
            if STORE_READERS.contains(&base(program))
                && words.iter().any(|w| w.contains("prova.db"))
            {
                return Some(Block::Store);
            }
            // As typed, or with options left out (`make -j4 test`).
            let plain: Vec<String> = std::iter::once(program.clone())
                .chain(words[1..].iter().filter(|w| !w.starts_with('-')).cloned())
                .collect();
            let starts =
                |w: &[String], key: &[String]| w.len() >= key.len() && w[..key.len()] == *key;
            for (suite, key) in suites {
                if !key.is_empty() && (starts(words, key) || starts(&plain, key)) {
                    return Some(Block::Suite {
                        suite: suite.clone(),
                        key: key.join(" "),
                    });
                }
            }
        }
    }
    None
}

/// Programs that read a file's content (a store read when given prova.db).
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
    "cat",
    "less",
    "more",
    "head",
    "tail",
    "strings",
    "xxd",
    "hexdump",
    "od",
    "grep",
    "rg",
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
/// hand: `go test`, `pytest`, `python -m pytest`, `uv run pytest`; the
/// whole first command for anything else (`./run-tests.sh --ci`). Taken
/// from the last command of the line (after `cd x &&`, `npm ci &&`).
pub fn suite_key(run: &str) -> Vec<String> {
    let code = without_heredoc_bodies(run);
    let Some(words) = pipelines(&code)
        .into_iter()
        .filter_map(|p| p.into_iter().next())
        .map(|s| program_words(&s))
        .rfind(|w| w.first().is_some_and(|p| !SETUP.contains(&p.as_str())))
    else {
        return Vec::new();
    };
    let prog = words[0].as_str();
    let after_options = |from: usize| {
        words[from..]
            .iter()
            .position(|w| !w.starts_with('-'))
            .map(|i| from + i)
    };
    if MULTI.contains(&prog) || matches!(prog, "npx" | "pnpx" | "bunx") {
        // The action without the options before it: `make -j4 test` is
        // `make test` (matched with options left out).
        return std::iter::once(words[0].clone())
            .chain(after_options(1).map(|i| words[i].clone()))
            .collect();
    }
    let n = if RUNNERS.contains(&base(prog)) {
        1
    } else if matches!(base(prog), "python" | "python3" | "sh" | "bash" | "zsh") {
        match words.get(1).map(String::as_str) {
            Some("-m") => 3,
            Some(_) => 2,
            None => 1,
        }
    } else if matches!(prog, "uv" | "poetry" | "pipenv" | "pdm" | "hatch")
        && words.get(1).is_some_and(|w| w == "run")
    {
        3
    } else {
        words.len()
    };
    words[..n.min(words.len())].to_vec()
}

/// Commands that prepare rather than test (`cd x && npm test`).
const SETUP: &[&str] = &[
    "cd", "rm", "mkdir", "export", "set", "true", ":", "echo", "printf", "test", "[", "source",
    ".", "unset", "trap", "ulimit", "umask", "pushd", "popd",
];

fn base(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

fn is_prova(words: &[String]) -> bool {
    words.first().is_some_and(|p| base(p) == "prova")
}

/// A simple command's words from the program on: leading variable
/// assignments and wrappers (`sudo`, `env`, `time`, `timeout 60`, ...) are
/// dropped, redirections too.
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
                // Shell keywords before a command (`do`, `then`, `!`).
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

/// Drops heredoc bodies: they are data (a commit message), not commands.
fn without_heredoc_bodies(command: &str) -> String {
    let mut out = String::new();
    let mut tag: Option<String> = None;
    for line in command.lines() {
        if let Some(t) = &tag {
            if line.trim() == t {
                tag = None;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
        if let Some(i) = line.find("<<") {
            let rest = line[i + 2..].trim_start_matches(['-', '~']).trim_start();
            let rest = rest.trim_start_matches(['\'', '"']);
            let t: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            // `<<<` is a here-string, not a heredoc.
            if !t.is_empty() && !line[i..].starts_with("<<<") {
                tag = Some(t);
            }
        }
    }
    out
}

/// The pipelines of a shell line, each a list of stage texts. Lists
/// (`;`, `&&`, `||`, `&`, newlines), groups, and command substitutions
/// split pipelines; an unquoted `|` (or `|&`) splits stages. Quotes and
/// backslashes are kept for `shell_words`.
fn pipelines(code: &str) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut pipeline: Vec<String> = Vec::new();
    let mut stage = String::new();
    let end_stage = |stage: &mut String, pipeline: &mut Vec<String>| {
        if !stage.trim().is_empty() {
            pipeline.push(std::mem::take(stage));
        }
        stage.clear();
    };
    let end_pipeline =
        |stage: &mut String, pipeline: &mut Vec<String>, out: &mut Vec<Vec<String>>| {
            if !stage.trim().is_empty() {
                pipeline.push(std::mem::take(stage));
            }
            stage.clear();
            if !pipeline.is_empty() {
                out.push(std::mem::take(pipeline));
            }
        };
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;
    let (mut single, mut double) = (false, false);
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if single {
            stage.push(c);
            single = c != '\'';
            i += 1;
            continue;
        }
        if c == '\\' {
            stage.push(c);
            if let Some(n) = next {
                stage.push(n);
            }
            i += 2;
            continue;
        }
        if double {
            stage.push(c);
            double = c != '"';
            i += 1;
            continue;
        }
        match c {
            '\'' => {
                single = true;
                stage.push(c);
            }
            '"' => {
                double = true;
                stage.push(c);
            }
            '|' if next == Some('|') => {
                end_pipeline(&mut stage, &mut pipeline, &mut out);
                i += 1;
            }
            '|' => {
                end_stage(&mut stage, &mut pipeline);
                if next == Some('&') {
                    i += 1;
                }
            }
            '&' if next == Some('&') => {
                end_pipeline(&mut stage, &mut pipeline, &mut out);
                i += 1;
            }
            // `2>&1`, `>&2`, `&>log`: a redirection, not a list.
            '&' if i > 0 && matches!(chars[i - 1], '>' | '<') || next == Some('>') => {
                stage.push(c);
            }
            '&' | ';' | '\n' | '(' | ')' | '`' | '{' | '}' => {
                end_pipeline(&mut stage, &mut pipeline, &mut out);
            }
            '$' if next == Some('(') => {
                end_pipeline(&mut stage, &mut pipeline, &mut out);
                i += 1;
            }
            _ => stage.push(c),
        }
        i += 1;
    }
    end_pipeline(&mut stage, &mut pipeline, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::{Block, check, suite_key};

    fn suites() -> Vec<(String, Vec<String>)> {
        [
            ("unit", "go test ./..."),
            ("py", "cd api && uv run pytest -q"),
            ("ci", "./scripts/ci.sh --all"),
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
        let k = |r: &str| suite_key(r).join(" ");
        assert_eq!(k("go test ./..."), "go test");
        assert_eq!(k("go test -count=1 ./..."), "go test");
        assert_eq!(k("cd api && uv run pytest -q"), "uv run pytest");
        assert_eq!(k("pytest -q tests"), "pytest");
        assert_eq!(k("python -m pytest -x"), "python -m pytest");
        assert_eq!(k("npm ci && npm test"), "npm test");
        assert_eq!(k("make -j4 test"), "make test");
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
    fn guard_blocks_what_bypasses_prova_and_allows_the_rest() {
        let s = suites();
        let blocked = |c: &str| check(c, &s);
        let piped = Some(Block::Piped);
        // Output piped or scripted over.
        assert_eq!(
            blocked("prova exp status e | grep -E '^(ACCEPT|REJECT)'"),
            piped
        );
        assert_eq!(
            blocked("prova exp export e | python3 -c 'import json'"),
            piped
        );
        assert_eq!(blocked("./bin/prova run unit |& tail -5"), piped);
        assert_eq!(
            blocked("cd x && prova exp wait e --max-wait 9m | head -6"),
            piped
        );
        assert_eq!(
            blocked("for e in a b; do prova exp status $e | cut -c1-80; done"),
            piped
        );
        // Not piped: redirections, `||`, input into prova, text in quotes.
        assert_eq!(blocked("prova exp status e 2>&1"), None);
        assert_eq!(
            blocked("prova run unit >/dev/null 2>&1 || echo failed"),
            None
        );
        assert_eq!(blocked("echo x | prova exp new e -- ./w.sh"), None);
        assert_eq!(blocked("git commit -m 'use prova status | grep'"), None);
        assert_eq!(
            blocked("git commit -F - <<'EOF'\nprova exp status e | grep x\ngo test ./...\nEOF\n"),
            None
        );
        assert_eq!(blocked("prova exp export e --output ev.json"), None);
        // The store.
        assert_eq!(
            blocked("sqlite3 ~/.local/share/prova/prova.db 'select * from trials'"),
            Some(Block::Store)
        );
        assert_eq!(blocked("ls -l ~/.local/share/prova/prova.db"), None);
        // A suite's command without prova; through prova it is fine.
        let unit = Some(Block::Suite {
            suite: "unit".into(),
            key: "go test".into(),
        });
        assert_eq!(blocked("go test -run TestAdd ./calc"), unit);
        assert_eq!(blocked("cd calc && timeout 120 go test ./..."), unit);
        assert_eq!(blocked("GOFLAGS=-count=1 go test ./..."), unit);
        assert_eq!(blocked("prova run unit --select TestAdd"), None);
        assert_eq!(blocked("prova run -- go test ./..."), None);
        assert_eq!(blocked("go build ./..."), None);
        assert_eq!(blocked("go vet ./... && go test ./x"), unit);
        assert!(matches!(
            blocked("uv run pytest tests/test_api.py -k login"),
            Some(Block::Suite { suite, .. }) if suite == "py"
        ));
        assert_eq!(blocked("uv run ruff check"), None);
        assert!(matches!(
            blocked("./scripts/ci.sh --all"),
            Some(Block::Suite { suite, .. }) if suite == "ci"
        ));
        assert_eq!(blocked("./scripts/ci.sh --lint"), None);
        assert!(matches!(
            blocked("cargo nextest run -p prova-core"),
            Some(Block::Suite { suite, .. }) if suite == "medium"
        ));
        assert_eq!(blocked("cargo build && cargo clippy"), None);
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
