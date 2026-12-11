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
    /// Nothing comparable.
    None,
}

impl Pick {
    pub fn id(&self) -> Option<&str> {
        match self {
            Pick::Scope(id) | Pick::Ancestor(id) => Some(id),
            Pick::None => None,
        }
    }
}

/// The scope and commit a stored run recorded. A run recorded before scopes
/// existed has its directory for scope and no commit.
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

/// Chooses among `candidates` (earlier runs, newest first) the one `run` is
/// compared with: the newest in its scope; else the newest whose commit is
/// an ancestor of its `HEAD`; else none.
pub fn choose(store: &Store, run: &str, candidates: &[String]) -> Result<Pick> {
    if candidates.is_empty() {
        return Ok(Pick::None);
    }
    let (scope, head, cwd) = of_run(store, run)?;
    let mut others = Vec::new();
    for id in candidates {
        let (their_scope, their_head, _) = of_run(store, id)?;
        if their_scope == scope {
            return Ok(Pick::Scope(id.clone()));
        }
        others.push((id, their_head));
    }
    if let Some(head) = head {
        for (id, their_head) in others {
            if let Some(h) = their_head
                && is_ancestor(Path::new(&cwd), &h, &head)
            {
                return Ok(Pick::Ancestor(id.clone()));
            }
        }
    }
    Ok(Pick::None)
}
