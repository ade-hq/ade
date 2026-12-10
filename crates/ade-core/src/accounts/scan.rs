//! A bounded, generic scan for client homes that hold a sign-in (accounts.md 2.2).
//!
//! The scan knows no other program's folder layout. It lists directory entries
//! and looks at the names of the files a client keeps in its home. It never
//! opens a file, never follows a symbolic link, and stops at a depth, a count
//! and a time limit, reporting a partial result when one of them ended it.

use std::{
    collections::{HashSet, VecDeque},
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use crate::wire::accounts::AccountClient;

/// Directories below the root that are looked at: the root is depth 0.
pub const MAX_DEPTH: usize = 6;
pub const BUDGET: Duration = Duration::from_secs(2);
pub const MAX_FOUND: usize = 64;
/// Time the caller waits past the budget for a walk stuck in the file system.
const GRACE: Duration = Duration::from_millis(250);
/// Where nothing of a client's home lives and where trees are large.
const SKIP_NAMES: [&str; 12] = [
    "node_modules",
    ".cache",
    ".git",
    ".worktrees",
    "worktrees",
    ".cargo",
    ".rustup",
    ".npm",
    ".gradle",
    ".bun",
    ".m2",
    ".pnpm-store",
];

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_depth: usize,
    pub budget: Duration,
    pub max_found: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_depth: MAX_DEPTH,
            budget: BUDGET,
            max_found: MAX_FOUND,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub client: AccountClient,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scan {
    pub homes: Vec<Found>,
    /// A limit ended the walk before every directory was looked at.
    pub partial: bool,
}

/// Walk `roots` (in this order, each directory once) breadth first, so that a
/// short budget still finds the homes nearest the roots. `skip` lists whole
/// directories that are never entered, such as the projects folder.
pub fn scan(roots: &[PathBuf], skip: &[PathBuf], limits: Limits) -> Scan {
    let shared = Arc::new(Mutex::new(Scan::default()));
    let (done, finished) = mpsc::channel();
    let walker = Walker {
        roots: roots.to_vec(),
        // The walk compares on resolved paths, so a skipped folder reached
        // through a linked parent is still skipped.
        skip: skip
            .iter()
            .map(|path| fs::canonicalize(path).unwrap_or_else(|_| path.clone()))
            .collect(),
        limits,
        until: Instant::now() + limits.budget,
        shared: Arc::clone(&shared),
    };
    // A directory on a stalled mount can block `read_dir` past any deadline
    // the walk checks itself, so the caller waits on a channel instead.
    thread::spawn(move || {
        walker.walk();
        let _ = done.send(());
    });
    let ended = finished.recv_timeout(limits.budget + GRACE).is_ok();
    let mut scan = shared.lock().expect("scan poisoned").clone();
    scan.partial |= !ended;
    scan
}

struct Walker {
    roots: Vec<PathBuf>,
    skip: Vec<PathBuf>,
    limits: Limits,
    until: Instant,
    shared: Arc<Mutex<Scan>>,
}

impl Walker {
    fn walk(&self) {
        let mut seen = HashSet::new();
        // A root follows the rules of a child: its last component is not a
        // link, and its resolved path is not a skipped name or inside a
        // skipped folder. A link higher up (`/home` to `/var/home`) is an
        // ordinary layout and is allowed. Each root is walked by its resolved
        // path; a home is reported under the root as it was given.
        let mut origins: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut queue: VecDeque<(PathBuf, usize, usize)> = VecDeque::new();
        for root in &self.roots {
            let Some(resolved) = self.admitted_root(root) else {
                continue;
            };
            if seen.insert(resolved.clone()) {
                queue.push_back((resolved.clone(), 0, origins.len()));
                origins.push((root.clone(), resolved));
            }
        }
        while let Some((directory, depth, origin)) = queue.pop_front() {
            if Instant::now() >= self.until {
                return self.stop();
            }
            let Ok(entries) = fs::read_dir(&directory) else {
                continue;
            };
            let mut files = HashSet::new();
            let mut folders = HashSet::new();
            let mut children = Vec::new();
            for entry in entries {
                if Instant::now() >= self.until {
                    return self.stop();
                }
                let Ok(entry) = entry else { continue };
                // `DirEntry::file_type` does not follow a link: a link is
                // neither a file nor a folder here.
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                let name = entry.file_name();
                if kind.is_file() {
                    files.insert(name);
                } else if kind.is_dir() {
                    children.push(name.clone());
                    folders.insert(name);
                }
            }
            let clients = clients_of(&files, &folders);
            if !clients.is_empty() {
                let mut shared = self.shared.lock().expect("scan poisoned");
                for client in clients {
                    if shared.homes.len() >= self.limits.max_found {
                        shared.partial = true;
                        return;
                    }
                    let (given, resolved) = &origins[origin];
                    let path = directory.strip_prefix(resolved).map_or_else(
                        |_| directory.clone(),
                        |rest| {
                            if rest.as_os_str().is_empty() {
                                given.clone()
                            } else {
                                given.join(rest)
                            }
                        },
                    );
                    shared.homes.push(Found { client, path });
                }
                // A client home holds history and plug-ins, not other homes.
                continue;
            }
            // The depth limit is the scan's reach, not a cut-off: only the
            // time and count limits make a result partial.
            if depth >= self.limits.max_depth {
                continue;
            }
            children.sort();
            for name in children {
                let path = directory.join(&name);
                if self.skipped(&name, &path) || !seen.insert(path.clone()) {
                    continue;
                }
                queue.push_back((path, depth + 1, origin));
            }
        }
    }

    /// The resolved path to walk for `root`, or `None` when the root may not
    /// be walked.
    fn admitted_root(&self, root: &Path) -> Option<PathBuf> {
        let is_folder = fs::symlink_metadata(root).is_ok_and(|meta| meta.file_type().is_dir());
        if !is_folder {
            return None;
        }
        let resolved = fs::canonicalize(root).ok()?;
        let named = resolved
            .file_name()
            .is_some_and(|name| SKIP_NAMES.iter().any(|skipped| name == OsStr::new(skipped)));
        let inside = self
            .skip
            .iter()
            .any(|skipped| resolved.starts_with(skipped));
        (!named && !inside).then_some(resolved)
    }

    fn skipped(&self, name: &OsStr, path: &Path) -> bool {
        SKIP_NAMES.iter().any(|skipped| name == OsStr::new(skipped))
            || self.skip.iter().any(|skipped| skipped == path)
    }

    fn stop(&self) {
        self.shared.lock().expect("scan poisoned").partial = true;
    }
}

/// The clients whose sign-in files this directory holds, from the names of its
/// entries alone.
fn clients_of(
    files: &HashSet<std::ffi::OsString>,
    folders: &HashSet<std::ffi::OsString>,
) -> Vec<AccountClient> {
    let file = |name: &str| files.contains(OsStr::new(name));
    let folder = |name: &str| folders.contains(OsStr::new(name));
    let mut clients = Vec::new();
    if file(".claude.json") && file(".credentials.json") {
        clients.push(AccountClient::ClaudeCode);
    }
    if file("auth.json") && (file("config.toml") || folder("sessions")) {
        clients.push(AccountClient::Codex);
    }
    // Gemini CLI shares these two filenames and writes a Google account cache.
    if file("oauth_creds.json") && file("settings.json") && !file("google_accounts.json") {
        clients.push(AccountClient::QwenCode);
    }
    clients
}

#[cfg(test)]
mod tests {
    use std::fs;

    use ade_platform::fixture_fs::{deny_reading, link_directory, link_file};

    use super::*;

    fn touch(directory: &Path, name: &str) {
        fs::create_dir_all(directory).unwrap();
        fs::write(directory.join(name), b"x").unwrap();
    }

    fn claude(directory: &Path) {
        touch(directory, ".claude.json");
        touch(directory, ".credentials.json");
    }

    fn found(scan: &Scan) -> Vec<(AccountClient, PathBuf)> {
        let mut homes: Vec<_> = scan
            .homes
            .iter()
            .map(|home| (home.client, home.path.clone()))
            .collect();
        homes.sort_by(|a, b| a.1.cmp(&b.1));
        homes
    }

    fn walk(root: &Path, skip: &[PathBuf]) -> Scan {
        scan(&[root.to_owned()], skip, Limits::default())
    }

    #[test]
    fn finds_exactly_the_homes_within_reach() {
        let tree = tempfile::tempdir().unwrap();
        let root = tree.path();
        // Depth 1, depth 4, and depth 7: one past the limit of 6.
        claude(&root.join("one"));
        claude(&root.join("a/b/c/four"));
        claude(&root.join("a/b/c/d/e/f/seven"));
        // A Claude Code folder without a sign-in is not a candidate.
        touch(&root.join("no-sign-in"), ".claude.json");
        touch(&root.join("only-sign-in"), ".credentials.json");
        // A Codex home: `auth.json` with `config.toml`, or with `sessions/`.
        let codex = root.join("tools/codex-work");
        touch(&codex, "auth.json");
        touch(&codex, "config.toml");
        let codex_sessions = root.join("tools/codex-sessions");
        touch(&codex_sessions, "auth.json");
        fs::create_dir_all(codex_sessions.join("sessions")).unwrap();
        // `auth.json` alone says nothing about which program wrote it.
        touch(&root.join("tools/lone-auth"), "auth.json");
        // A Qwen Code home.
        let qwen = root.join("tools/qwen");
        touch(&qwen, "oauth_creds.json");
        touch(&qwen, "settings.json");

        let scan = walk(root, &[]);

        assert_eq!(
            found(&scan),
            vec![
                (AccountClient::ClaudeCode, root.join("a/b/c/four")),
                (AccountClient::ClaudeCode, root.join("one")),
                (AccountClient::Codex, codex_sessions),
                (AccountClient::Codex, codex),
                (AccountClient::QwenCode, qwen),
            ]
        );
        assert!(!scan.partial, "the depth limit is not a cut-off");
    }

    #[test]
    fn does_not_find_a_gemini_cli_home_as_qwen() {
        let tree = tempfile::tempdir().unwrap();
        let home = tree.path().join("archived-home");
        touch(&home, "oauth_creds.json");
        touch(&home, "settings.json");
        touch(&home, "google_accounts.json");

        let scan = walk(tree.path(), &[]);

        assert_eq!(found(&scan), vec![]);
        assert!(!scan.partial);
    }

    #[test]
    fn skips_the_named_and_the_listed_folders() {
        let tree = tempfile::tempdir().unwrap();
        let root = tree.path();
        for skipped in ["node_modules", ".cache", ".git", "worktrees", ".worktrees"] {
            claude(&root.join(skipped).join("home"));
        }
        let projects = root.join("project");
        claude(&projects.join("app/home"));
        claude(&root.join("kept"));

        let scan = walk(root, std::slice::from_ref(&projects));

        assert_eq!(
            found(&scan),
            vec![(AccountClient::ClaudeCode, root.join("kept"))]
        );
    }

    #[test]
    fn a_root_follows_the_rules_of_a_child() {
        let tree = tempfile::tempdir().unwrap();
        let root = tree.path();
        claude(&root.join("real/home"));
        // A configuration folder that is a link to another place.
        link_directory(&root.join("real"), &root.join("config-link")).unwrap();
        // A root inside the projects folder, inside ADE's accounts folder,
        // and one that carries a skipped name.
        let projects = root.join("project");
        claude(&projects.join("app/home"));
        let accounts = root.join("data/accounts");
        claude(&accounts.join("claude_code/one"));
        claude(&root.join("node_modules/home"));

        let scan = scan(
            &[
                root.join("config-link"),
                projects.join("app"),
                accounts.join("claude_code"),
                root.join("node_modules"),
            ],
            &[projects, accounts],
            Limits::default(),
        );

        assert_eq!(found(&scan), vec![]);
        assert!(!scan.partial);
    }

    #[test]
    fn a_root_below_a_linked_parent_is_walked_but_its_exclusions_hold() {
        let tree = tempfile::tempdir().unwrap();
        let root = tree.path();
        // `parent-link` stands for `/home` being a link to `/var/home`.
        claude(&root.join("real/config/tool/work"));
        claude(&root.join("real/project/app/home"));
        link_directory(&root.join("real"), &root.join("parent-link")).unwrap();

        // The root sits below the linked parent; the skipped projects folder
        // is named through the real path and the root through the link.
        let found_below_link = scan(
            &[root.join("parent-link/config")],
            &[root.join("real/project")],
            Limits::default(),
        );
        assert_eq!(
            found(&found_below_link),
            vec![(
                AccountClient::ClaudeCode,
                root.join("parent-link/config/tool/work")
            )]
        );

        // A root that is physically inside the skipped folder is not walked,
        // however the path to it is written.
        let inside_skipped = scan(
            &[root.join("parent-link/project/app")],
            &[root.join("real/project")],
            Limits::default(),
        );
        assert_eq!(found(&inside_skipped), vec![]);
        let skipped_through_link = scan(
            &[root.join("real/project/app")],
            &[root.join("parent-link/project")],
            Limits::default(),
        );
        assert_eq!(found(&skipped_through_link), vec![]);
    }

    #[test]
    fn does_not_enter_a_home_it_found() {
        let tree = tempfile::tempdir().unwrap();
        let home = tree.path().join("outer");
        claude(&home);
        claude(&home.join("plugins/inner"));

        let scan = walk(tree.path(), &[]);

        assert_eq!(found(&scan), vec![(AccountClient::ClaudeCode, home)]);
    }

    #[test]
    fn follows_no_symbolic_link() {
        let tree = tempfile::tempdir().unwrap();
        let root = tree.path();
        claude(&root.join("real"));
        // A loop back to the root, a link to a folder holding a home, and a
        // link standing in for a sign-in file.
        link_directory(root, &root.join("real-sub-loop")).unwrap();
        fs::create_dir_all(root.join("loop")).unwrap();
        link_directory(root, &root.join("loop/up")).unwrap();
        claude(&root.join("elsewhere/target"));
        link_directory(&root.join("elsewhere"), &root.join("linked")).unwrap();
        touch(&root.join("faked"), ".claude.json");
        link_file(
            &root.join("real/.credentials.json"),
            &root.join("faked/.credentials.json"),
        )
        .unwrap();

        let scan = walk(root, &[]);

        assert_eq!(
            found(&scan),
            vec![
                (AccountClient::ClaudeCode, root.join("elsewhere/target")),
                (AccountClient::ClaudeCode, root.join("real")),
            ]
        );
        assert!(!scan.partial);
    }

    #[test]
    fn never_opens_a_file() {
        let tree = tempfile::tempdir().unwrap();
        let root = tree.path();
        let home = root.join("locked");
        claude(&home);
        let codex = root.join("codex");
        touch(&codex, "auth.json");
        touch(&codex, "config.toml");
        // A file nobody can open: finding the homes proves the scan looked at
        // names only. (Run as an administrator, an open would succeed and
        // this test would prove nothing; CI does not run as one.)
        for file in [
            home.join(".claude.json"),
            home.join(".credentials.json"),
            codex.join("auth.json"),
            codex.join("config.toml"),
        ] {
            deny_reading(&file).unwrap();
        }

        let scan = walk(root, &[]);

        assert_eq!(
            found(&scan),
            vec![
                (AccountClient::Codex, codex),
                (AccountClient::ClaudeCode, home),
            ]
        );
    }

    #[test]
    fn an_exhausted_budget_ends_the_walk_marked_partial() {
        let tree = tempfile::tempdir().unwrap();
        claude(&tree.path().join("one"));

        let started = Instant::now();
        let scan = scan(
            &[tree.path().to_owned()],
            &[],
            Limits {
                budget: Duration::ZERO,
                ..Limits::default()
            },
        );

        assert!(scan.partial);
        assert!(scan.homes.is_empty());
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn the_count_limit_ends_the_walk_marked_partial() {
        let tree = tempfile::tempdir().unwrap();
        for name in ["a", "b", "c"] {
            claude(&tree.path().join(name));
        }

        let scan = scan(
            &[tree.path().to_owned()],
            &[],
            Limits {
                max_found: 2,
                ..Limits::default()
            },
        );

        assert!(scan.partial);
        assert_eq!(scan.homes.len(), 2);
    }

    #[test]
    fn a_wide_and_deep_tree_finishes_within_the_budget() {
        let tree = tempfile::tempdir().unwrap();
        let root = tree.path();
        for width in 0..40 {
            let mut folder = root.join(format!("w{width}"));
            for depth in 0..9 {
                folder = folder.join(format!("d{depth}"));
            }
            fs::create_dir_all(&folder).unwrap();
        }
        claude(&root.join("w3/d0/d1/home"));

        let started = Instant::now();
        let scan = walk(root, &[]);

        assert_eq!(
            found(&scan),
            vec![(AccountClient::ClaudeCode, root.join("w3/d0/d1/home"))]
        );
        assert!(!scan.partial);
        assert!(started.elapsed() < BUDGET);
    }
}
