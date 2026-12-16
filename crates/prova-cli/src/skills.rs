//! Skills shipped inside the binary (ADR 0012): always match this version.

/// (skill name, relative path, content)
pub const FILES: &[(&str, &str, &str)] = &[
    (
        "prova-adopt",
        "SKILL.md",
        include_str!("../../../skills/prova-adopt/SKILL.md"),
    ),
    (
        "prova-test",
        "SKILL.md",
        include_str!("../../../skills/prova-test/SKILL.md"),
    ),
    (
        "prova-test",
        "references/results.md",
        include_str!("../../../skills/prova-test/references/results.md"),
    ),
    (
        "prova-experiment",
        "SKILL.md",
        include_str!("../../../skills/prova-experiment/SKILL.md"),
    ),
    (
        "prova-experiment",
        "references/integrity.md",
        include_str!("../../../skills/prova-experiment/references/integrity.md"),
    ),
    (
        "prova-spec",
        "SKILL.md",
        include_str!("../../../skills/prova-spec/SKILL.md"),
    ),
    (
        "prova-spec",
        "references/conformance.md",
        include_str!("../../../skills/prova-spec/references/conformance.md"),
    ),
    (
        "prova-spec",
        "references/lean.md",
        include_str!("../../../skills/prova-spec/references/lean.md"),
    ),
    (
        "prova-spec",
        "examples/ipam.qnt",
        include_str!("../../../skills/prova-spec/examples/ipam.qnt"),
    ),
    (
        "prova-spec",
        "examples/shortest.qnt",
        include_str!("../../../skills/prova-spec/examples/shortest.qnt"),
    ),
    (
        "prova-review",
        "SKILL.md",
        include_str!("../../../skills/prova-review/SKILL.md"),
    ),
    (
        "prova-review",
        "references/comments.md",
        include_str!("../../../skills/prova-review/references/comments.md"),
    ),
    (
        "prova-review",
        "references/coverage.md",
        include_str!("../../../skills/prova-review/references/coverage.md"),
    ),
    (
        "prova-review",
        "examples/snat.qnt",
        include_str!("../../../skills/prova-review/examples/snat.qnt"),
    ),
    (
        "prova-rust",
        "SKILL.md",
        include_str!("../../../skills/prova-rust/SKILL.md"),
    ),
    (
        "prova-rust",
        "references/pitfalls.md",
        include_str!("../../../skills/prova-rust/references/pitfalls.md"),
    ),
    (
        "prova-go",
        "SKILL.md",
        include_str!("../../../skills/prova-go/SKILL.md"),
    ),
    (
        "prova-python",
        "SKILL.md",
        include_str!("../../../skills/prova-python/SKILL.md"),
    ),
    (
        "prova-ts",
        "SKILL.md",
        include_str!("../../../skills/prova-ts/SKILL.md"),
    ),
    (
        "prova-java",
        "SKILL.md",
        include_str!("../../../skills/prova-java/SKILL.md"),
    ),
    (
        "prova-csharp",
        "SKILL.md",
        include_str!("../../../skills/prova-csharp/SKILL.md"),
    ),
];

/// Workflow skills are always installed; language skills when detected.
pub const WORKFLOW: &[&str] = &[
    "prova-adopt",
    "prova-test",
    "prova-experiment",
    "prova-spec",
    "prova-review",
];

pub const AGENTS_SECTION: &str = "<!-- prova:begin -->
## Tests and experiments: use prova

This project runs tests and performance experiments through `prova`.
Do not run test commands directly or wrap them in timeouts.

- Tests: `prova run <suite> --until first-failure` (or `--until done`); fix the first
  failure while it runs. Several suites: `prova run a b c --until done` (a line
  each, the full output only for one that did not pass), never a shell loop.
  Skill: `prova-test`.
- Claims that a change is better (faster, fewer steps, more accurate): `prova exp ...` with a
  frozen protocol and a verdict. Skill: `prova-experiment`.
- Algorithms and protocols: write the specification first, check it, then
  implement and judge with it as the oracle. Skill: `prova-spec`.
- Reviewing a change to a protocol or state machine: state the contract, model
  the change, replay counterexamples through the real code, dry-run comments
  and post only on approval. Skill: `prova-review`.
- The exit code is the verdict: a run passes when the command exits 0 and
  fails on any other exit. Keep the runner's exit intact in scripts (a pipe
  without `pipefail`, `|| true`, make's `-` and `; exit 0` turn a failure
  into a pass); `prova adopt` names those lines, and a `note:` under a
  pass says what the output showed that the exit did not.
- Suites are in `prova.toml`; no `prova.toml` yet? Start with skill
  `prova-adopt`. History lives in the prova home (`PROVA_HOME`, default
  `~/.local/share/prova`), shared by all clones and worktrees.
- Read prova's output whole; never filter it with grep, head or tail, or
  script over its JSON: it is short and ends with warnings and the `next:`
  command. Experiments: `prova exp status a b c` (verdict first, a short
  block each), `prova exp trials --since N`, `prova exp list [PATTERN]`.
  Commands from other tools (`show`, `runs`, `log`, `compare`) get the real
  one: `prova status`, `prova output`, `prova diff`. A missing view is a prova bug to
  report, not a script to write. In Claude Code, the `prova guard` hook
  that `prova init` installs blocks filtered output, reads of prova's
  store and, once `prova.toml` defines suites, their commands run without
  prova.
- The skills are in `.agents/skills/<name>/SKILL.md` (also `.claude/skills/`):
  read the one named above when its task comes up.
<!-- prova:end -->
";

#[cfg(test)]
mod tests {
    /// Every file under `skills/` must be embedded, and nothing else.
    #[test]
    fn all_skill_files_are_embedded() {
        fn walk(dir: &std::path::Path, base: &std::path::Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, base, out);
                } else {
                    out.push(p.strip_prefix(base).unwrap().to_string_lossy().into_owned());
                }
            }
        }
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
        let mut on_disk = Vec::new();
        walk(&base, &base, &mut on_disk);
        on_disk.sort();
        let mut embedded: Vec<String> = super::FILES
            .iter()
            .map(|(s, r, _)| format!("{s}/{r}"))
            .collect();
        embedded.sort();
        assert_eq!(embedded, on_disk);
    }
}
