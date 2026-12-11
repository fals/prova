//! The worktree a run belongs to (ADR 0040 section 4).
//!
//! Many agents work in many git worktrees of one repository, all sharing one
//! `PROVA_HOME`, and so one store. A run's *scope* is
//! `realpath(git rev-parse --show-toplevel)` of its directory, or the
//! realpath of the directory outside git. `prova status` lists the runs of
//! the current scope, and the "last passing run" a run is compared with
//! prefers a pass of its own scope. A test's history stays shared by every
//! worktree (ADR 0014): only these two views are scoped.

use std::path::Path;
use std::process::{Command, Stdio};

use crate::store::{Result, Store};

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("--no-optional-locks")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (out.status.success() && !s.is_empty()).then_some(s)
}

fn real(p: &Path) -> String {
    p.canonicalize()
        .unwrap_or_else(|_| p.to_path_buf())
        .display()
        .to_string()
}

/// The scope of a directory: its work tree's root, else the directory.
pub fn scope_of(dir: &Path) -> String {
    match git(dir, &["rev-parse", "--show-toplevel"]) {
        Some(top) => real(Path::new(&top)),
        None => real(dir),
    }
}

/// The commit `HEAD` points at in `dir`, if it is in a git work tree.
pub fn head_of(dir: &Path) -> Option<String> {
    git(dir, &["rev-parse", "HEAD"])
}

/// Whether `commit` is an ancestor of (or equal to) `HEAD` in `dir`.
fn is_ancestor(dir: &Path, commit: &str, head: &str) -> bool {
    Command::new("git")
        .arg("--no-optional-locks")
        .args(["merge-base", "--is-ancestor", commit, head])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Which earlier pass a run is compared with, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// A pass in the run's own scope.
    Scope(String),
    /// No pass in scope: the newest pass of another worktree whose commit is
    /// an ancestor of this run's `HEAD`.
    Ancestor(String),
    /// Like `Ancestor`, at exactly this run's commit.
    SameCommit(String),
    /// Nothing comparable.
    None,
}

impl Pick {
    pub fn id(&self) -> Option<&str> {
        match self {
            Pick::Scope(id) | Pick::Ancestor(id) | Pick::SameCommit(id) => Some(id),
            Pick::None => None,
        }
    }
}

/// An earlier run a later one may be compared with.
#[derive(Debug, Clone)]
pub struct Cand {
    pub id: String,
    /// The commit it ran at, when recorded.
    pub head: Option<String>,
    /// What the caller's query also read (a test count).
    pub extra: u64,
}

/// The scope, commit and directory a stored run recorded. A run recorded
/// before scopes existed has its directory for scope and no commit.
pub fn of_run(store: &Store, run: &str) -> Result<(String, Option<String>, String)> {
    let row = store.run(run)?;
    let scope = row.origin["scope"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| real(Path::new(&row.cwd)));
    Ok((
        scope,
        row.origin["head"].as_str().map(str::to_owned),
        row.cwd,
    ))
}

/// Chooses the earlier run `run` is compared with: the newest in its scope;
/// else the newest whose commit is an ancestor of its `HEAD`; else none.
/// `find(scope, true)` gives the newest candidates in that scope (one is
/// enough), `find(scope, false)` the newest outside it; both newest first,
/// so an old pass of this scope is found whatever other worktrees ran since.
/// Each distinct commit is asked about once.
pub fn choose(
    store: &Store,
    run: &str,
    find: impl Fn(&str, bool) -> Result<Vec<Cand>>,
) -> Result<(Pick, Option<Cand>)> {
    let (scope, head, cwd) = of_run(store, run)?;
    if let Some(c) = find(&scope, true)?.into_iter().next() {
        return Ok((Pick::Scope(c.id.clone()), Some(c)));
    }
    if let Some(head) = head {
        let mut known: std::collections::HashMap<String, bool> = Default::default();
        for c in find(&scope, false)? {
            let Some(h) = c.head.clone() else { continue };
            let ancestor = *known
                .entry(h.clone())
                .or_insert_with(|| is_ancestor(Path::new(&cwd), &h, &head));
            if ancestor {
                let pick = if h == head {
                    Pick::SameCommit(c.id.clone())
                } else {
                    Pick::Ancestor(c.id.clone())
                };
                return Ok((pick, Some(c)));
            }
        }
    }
    Ok((Pick::None, None))
}
