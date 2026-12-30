use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "myserver-actions-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let repo = Self(dunce::canonicalize(&path).unwrap());
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["config", "user.name", "Git Action Test"]);
        repo.git(&["config", "user.email", "actions@example.test"]);
        repo.git(&["config", "core.autocrlf", "false"]);
        repo.git(&["config", "core.excludesFile", ".git/no-global-ignore"]);
        repo.git(&["config", "status.renames", "true"]);
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        let output = action_git(&self.0, args).unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.0.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.0.join(path)).unwrap()
    }

    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "fixture"]);
    }

    fn repo(&self) -> Repo {
        let head = action_git(&self.0, &["rev-parse", "--verify", "HEAD"]).unwrap();
        let head_hash = head
            .status
            .success()
            .then(|| String::from_utf8(head.stdout).unwrap().trim().to_owned());
        Repo {
            root: self.0.clone(),
            has_head: head_hash.is_some(),
            head_hash,
        }
    }

    fn act(
        &self,
        action: Action,
        file: &str,
        code: &str,
        orig_path: Option<&str>,
    ) -> Result<(), Response> {
        let repo = self.repo();
        validate_git_dir(&repo)?;
        apply_action(
            &repo,
            &ActionRequest {
                action,
                file: file.into(),
                code: code.into(),
                orig_path: orig_path.map(str::to_owned),
            },
        )
    }

    fn actions(&self, file: &str, code: &str, staged: bool) -> Vec<Action> {
        let output = self.git(&["status", "--porcelain=v2", "-z", "--untracked-files=all"]);
        let records = parse_status(output.as_bytes()).unwrap();
        let record = records
            .iter()
            .find(|record| record.path == file.as_bytes() && record.code == code)
            .unwrap_or_else(|| panic!("missing {file} {code}: {output:?}"));
        let repo = self.repo();
        ActionAvailability::new(&repo, &records).for_row(&repo, record, staged)
    }

    fn batch(
        &self,
        action: Action,
        files: &[(&str, &str, Option<&str>)],
    ) -> Result<usize, Response> {
        let repo = self.repo();
        validate_git_dir(&repo)?;
        apply_batch_action(
            &repo,
            &BatchActionRequest {
                action,
                files: files
                    .iter()
                    .map(|(file, code, orig_path)| BatchActionFile {
                        file: (*file).into(),
                        code: (*code).into(),
                        orig_path: orig_path.map(str::to_owned),
                    })
                    .collect(),
            },
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn batch_stage_unstage_and_discard_are_scoped_to_their_group() {
    let repo = Fixture::new();
    repo.write("a", "head\n");
    repo.write("b", "head\n");
    repo.commit();
    repo.write("a", "working a\n");
    repo.write("b", "working b\n");
    repo.write("c", "untracked\n");

    assert_eq!(
        repo.batch(
            Action::Stage,
            &[("a", ".M", None), ("b", ".M", None), ("c", "??", None)]
        )
        .unwrap(),
        3
    );
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "a\nb\nc\n");

    repo.write("a", "after stage\n");
    assert_eq!(
        repo.batch(
            Action::Unstage,
            &[("a", "MM", None), ("b", "M.", None), ("c", "A.", None)]
        )
        .unwrap(),
        3
    );
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "");
    assert!(!repo.git(&["ls-files"]).lines().any(|line| line == "c"));
    assert_eq!(repo.read("a"), "after stage\n");
    assert_eq!(repo.read("b"), "working b\n");
    assert_eq!(repo.read("c"), "untracked\n");

    assert_eq!(
        repo.batch(
            Action::Discard,
            &[("a", ".M", None), ("b", ".M", None), ("c", "??", None)]
        )
        .unwrap(),
        3
    );
    assert_eq!(repo.read("a"), "head\n");
    assert_eq!(repo.read("b"), "head\n");
    assert!(!repo.0.join("c").exists());
}

#[test]
fn batch_prevalidation_rejects_stale_entry_before_any_mutation() {
    let repo = Fixture::new();
    repo.write("a", "head\n");
    repo.write("b", "head\n");
    repo.commit();
    repo.write("a", "working a\n");
    repo.write("b", "working b\n");

    let stale = repo
        .batch(Action::Discard, &[("a", ".M", None), ("b", "MM", None)])
        .unwrap_err();
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    assert_eq!(repo.read("a"), "working a\n");
    assert_eq!(repo.read("b"), "working b\n");
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "");
}

#[test]
fn batch_rejects_empty_duplicate_and_ignore_requests() {
    let repo = Fixture::new();
    repo.write("a", "content\n");

    assert_eq!(
        repo.batch(Action::Stage, &[]).unwrap_err().status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        repo.batch(Action::Stage, &[("a", "??", None), ("a", "??", None)])
            .unwrap_err()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        repo.batch(Action::Ignore, &[("a", "??", None)])
            .unwrap_err()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert!(!repo.0.join(".gitignore").exists());
}

#[test]
fn discard_and_stage_preserve_unrelated_and_partially_staged_changes() {
    let repo = Fixture::new();
    let path = "nested/with space.txt";
    repo.write(path, "head\n");
    repo.write("neighbor", "head\n");
    repo.commit();
    repo.write(path, "staged\n");
    repo.git(&["add", "--", path]);
    repo.write(path, "unstaged\n");
    repo.write("neighbor", "neighbor edit\n");

    assert_eq!(
        repo.actions(path, "MM", false),
        [Action::Discard, Action::Stage]
    );
    repo.act(Action::Discard, path, "MM", None).unwrap();
    assert_eq!(repo.read(path), "staged\n");
    assert_eq!(repo.git(&["show", ":nested/with space.txt"]), "staged\n");

    fs::remove_file(repo.0.join(path)).unwrap();
    repo.act(Action::Discard, path, "MD", None).unwrap();
    assert_eq!(repo.read(path), "staged\n");
    fs::remove_file(repo.0.join(path)).unwrap();
    repo.act(Action::Stage, path, "MD", None).unwrap();
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-status"]),
        "D\tnested/with space.txt\n"
    );
    repo.act(Action::Unstage, path, "D.", None).unwrap();
    assert!(!repo.0.join(path).exists());
    assert_eq!(repo.git(&["show", ":nested/with space.txt"]), "head\n");
    assert_eq!(repo.read("neighbor"), "neighbor edit\n");
}

#[test]
fn untracked_and_unborn_index_actions_are_literal() {
    let repo = Fixture::new();
    let path = "folder/literal[a] with space";
    repo.write(path, "initial\n");
    repo.write("folder/literala with space", "neighbor\n");
    repo.write("folder/remove me", "untracked\n");

    assert_eq!(
        repo.actions(path, "??", false),
        [Action::Discard, Action::Stage, Action::Ignore]
    );
    repo.act(Action::Discard, "folder/remove me", "??", None)
        .unwrap();
    repo.act(Action::Stage, path, "??", None).unwrap();
    assert_eq!(repo.git(&["ls-files", "-z"]), format!("{path}\0"));
    assert!(!repo.0.join("folder/remove me").exists());
    assert!(!repo.repo().has_head);
    repo.write(path, "new worktree contents\n");
    repo.act(Action::Unstage, path, "AM", None).unwrap();
    assert!(repo.git(&["ls-files"]).is_empty());
    assert_eq!(repo.read(path), "new worktree contents\n");
    assert_eq!(repo.read("folder/literala with space"), "neighbor\n");
}

#[test]
fn staged_rename_unstages_both_index_paths_and_keeps_worktree_edits() {
    let repo = Fixture::new();
    repo.write("old file", "base\n");
    repo.write("other", "base\n");
    repo.commit();
    repo.git(&["mv", "--", "old file", "new file"]);
    repo.write("new file", "worktree\n");
    repo.write("other", "staged unrelated\n");
    repo.git(&["add", "--", "other"]);

    assert_eq!(repo.actions("new file", "RM", true), [Action::Unstage]);
    assert!(
        repo.act(Action::Unstage, "new file", "RM", Some("other"))
            .is_err()
    );
    repo.act(Action::Discard, "new file", "RM", Some("old file"))
        .unwrap();
    assert_eq!(repo.read("new file"), "base\n");
    repo.write("new file", "worktree\n");
    repo.act(Action::Unstage, "new file", "RM", Some("old file"))
        .unwrap();
    assert_eq!(repo.git(&["ls-files", "-z"]), "old file\0other\0");
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "other\n");
    assert_eq!(repo.read("new file"), "worktree\n");
    assert!(!repo.0.join("old file").exists());
}

#[test]
fn unstaged_rename_stages_only_destination_and_disallows_discard() {
    let repo = Fixture::new();
    repo.write("before", "base\n");
    repo.commit();
    fs::rename(repo.0.join("before"), repo.0.join("after")).unwrap();
    repo.git(&["add", "-N", "--", "after"]);

    assert_eq!(repo.actions("after", ".R", false), [Action::Stage]);
    assert_eq!(
        repo.act(Action::Discard, "after", ".R", Some("before"))
            .unwrap_err()
            .status(),
        StatusCode::CONFLICT
    );
    repo.act(Action::Stage, "after", ".R", Some("before"))
        .unwrap();
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-status"]),
        "A\tafter\n"
    );
    assert_eq!(repo.git(&["diff", "--name-status"]), "D\tbefore\n");
}

#[test]
fn conflict_index_requires_explicit_staging_of_resolution() {
    let repo = Fixture::new();
    repo.write("conflict", "base\n");
    repo.commit();
    repo.git(&["checkout", "-qb", "side"]);
    repo.write("conflict", "side\n");
    repo.commit();
    repo.git(&["checkout", "-q", "main"]);
    repo.write("conflict", "main\n");
    repo.commit();
    assert!(
        !action_git(&repo.0, &["merge", "side"])
            .unwrap()
            .status
            .success()
    );

    let conflicted = repo.read("conflict");
    assert_eq!(repo.actions("conflict", "UU", false), [Action::Stage]);
    assert!(repo.act(Action::Discard, "conflict", "UU", None).is_err());
    assert_eq!(repo.read("conflict"), conflicted);
    assert_eq!(repo.git(&["ls-files", "-u"]).lines().count(), 3);
    repo.write("conflict", "resolved\n");
    repo.act(Action::Stage, "conflict", "UU", None).unwrap();
    assert!(repo.git(&["ls-files", "-u"]).is_empty());
    assert_eq!(repo.git(&["show", ":conflict"]), "resolved\n");
}

#[test]
fn ignore_is_anchored_idempotent_and_preserves_existing_rules_and_index() {
    let repo = Fixture::new();
    repo.write("tracked", "base\n");
    repo.commit();
    repo.write("tracked", "edited\n");
    repo.write(".gitignore", "# existing\r\n*.log");
    #[cfg(not(windows))]
    let file = "nested/#! a[b] ";
    #[cfg(windows)]
    let file = "nested/#! a[b]";
    repo.write(file, "ignore me");
    repo.write("nested/#! ab", "keep");
    repo.write("elsewhere/nested/#! a[b]", "keep");

    repo.act(Action::Ignore, file, "??", None).unwrap();
    let ignore = repo.read(".gitignore");
    assert!(ignore.starts_with("# existing\r\n*.log\r\n/nested/\\#\\!\\ a\\[b\\]"));
    repo.git(&["check-ignore", "--", file]);
    let files = repo.git(&["ls-files", "--others", "--exclude-standard", "-z"]);
    assert!(files.contains("nested/#! ab\0"));
    assert!(files.contains("elsewhere/nested/#! a[b]\0"));
    repo.act(Action::Ignore, file, "??", None).unwrap();
    assert_eq!(repo.read(".gitignore"), ignore);
    assert!(repo.act(Action::Ignore, "tracked", ".M", None).is_err());
    assert_eq!(repo.git(&["ls-files"]), "tracked\n");
}

#[cfg(unix)]
#[test]
fn newline_names_cannot_inject_rules_and_gitignore_wildcards_are_escaped() {
    let repo = Fixture::new();
    let newline = "first\n!second";
    repo.write(newline, "file");
    assert_eq!(
        repo.actions(newline, "??", false),
        [Action::Discard, Action::Stage]
    );
    assert!(repo.act(Action::Ignore, newline, "??", None).is_err());
    assert!(!repo.0.join(".gitignore").exists());
    repo.act(Action::Stage, newline, "??", None).unwrap();
    assert_eq!(repo.git(&["ls-files", "-z"]), format!("{newline}\0"));

    let literal = "nested/[ab]*?\\end";
    repo.write(literal, "literal");
    repo.write("nested/ab-other-end", "neighbor");
    repo.act(Action::Ignore, literal, "??", None).unwrap();
    repo.git(&["check-ignore", "--", literal]);
    assert_eq!(
        repo.git(&["ls-files", "--others", "--exclude-standard"]),
        ".gitignore\nnested/ab-other-end\n"
    );
}

#[cfg(unix)]
#[test]
fn rejects_symlinks_and_metadata_paths_and_protects_external_ignore_target() {
    use std::os::unix::fs::symlink;
    let repo = Fixture::new();
    let outside = Fixture::new();
    outside.write("sentinel", "untouched\n");
    symlink(outside.0.join("sentinel"), repo.0.join("link")).unwrap();
    symlink(&outside.0, repo.0.join("directory")).unwrap();
    symlink(outside.0.join("sentinel"), repo.0.join(".gitignore")).unwrap();
    repo.write("file", "untracked\n");
    assert!(repo.actions("link", "??", false).is_empty());
    assert_eq!(
        repo.actions("file", "??", false),
        [Action::Discard, Action::Stage]
    );
    for file in ["link", "directory/sentinel", ".git/config", "../sentinel"] {
        assert!(
            repo.act(Action::Discard, file, "??", None).is_err(),
            "{file}"
        );
    }
    assert!(repo.act(Action::Ignore, "file", "??", None).is_err());
    assert_eq!(outside.read("sentinel"), "untouched\n");
}

#[test]
fn file_directory_replacements_and_changed_status_leave_other_paths_intact() {
    let repo = Fixture::new();
    repo.write("folder/old", "initial\n");
    repo.commit();
    fs::remove_file(repo.0.join("folder/old")).unwrap();
    fs::remove_dir(repo.0.join("folder")).unwrap();
    repo.write("folder", "replacement\n");
    assert_eq!(repo.actions("folder", "??", false), [Action::Discard]);
    assert!(repo.act(Action::Stage, "folder", "??", None).is_err());
    assert_eq!(repo.git(&["ls-files"]), "folder/old\n");
    repo.write("new", "file\n");
    repo.git(&["add", "--", "new"]);
    assert!(repo.act(Action::Discard, "new", "??", None).is_err());
    assert_eq!(repo.read("new"), "file\n");
}

#[test]
fn linked_worktree_index_is_isolated_from_primary_and_foreign_gitdirs() {
    let repo = Fixture::new();
    repo.write("tracked", "base\n");
    repo.commit();
    repo.git(&["worktree", "add", "-q", "--detach", "linked"]);
    let linked = Fixture(repo.0.join("linked"));
    linked.write("local only", "content");
    linked.act(Action::Stage, "local only", "??", None).unwrap();
    assert_eq!(linked.git(&["ls-files"]), "local only\ntracked\n");
    assert_eq!(repo.git(&["ls-files"]), "tracked\n");

    let other = Fixture::new();
    other.write(
        "gitfile/.git",
        &format!("gitdir: {}\n", repo.0.join(".git").display()),
    );
    let redirected = Fixture(other.0.join("gitfile"));
    assert_eq!(
        validate_git_dir(&redirected.repo()).unwrap_err().status(),
        StatusCode::FORBIDDEN
    );
}

#[test]
fn ignore_overrides_root_negations_and_reports_higher_priority_nested_rules() {
    let repo = Fixture::new();
    repo.write(".gitignore", "/nested/file\n!/nested/file\n");
    repo.write("nested/file", "");
    repo.act(Action::Ignore, "nested/file", "??", None).unwrap();
    repo.git(&["check-ignore", "--", "nested/file"]);

    repo.write("nested/.gitignore", "!file\n");
    let before = repo.read(".gitignore");
    assert_eq!(
        repo.act(Action::Ignore, "nested/file", "??", None)
            .unwrap_err()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(repo.read(".gitignore"), before);
}
