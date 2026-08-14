use std::ffi::OsStr;
use std::ffi::OsString;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use super::*;
use crate::GitToolingError;
use codex_protocol::shell_environment::scrub_non_inheritable_env_vars;
use codex_utils_absolute_path::AbsolutePathBuf;
use pretty_assertions::assert_eq;
use tempfile::TempDir;

const REMOVE_CHILD_PATH_ENV: &str = "CODEX_GIT_UTILS_REMOVE_CHILD_PATH";
const REMOVE_CHILD_PRIMARY_ENV: &str = "CODEX_GIT_UTILS_REMOVE_CHILD_PRIMARY";

fn git<I, S>(directory: &Path, args: I)
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args = args
        .into_iter()
        .map(|arg| arg.as_ref().to_os_string())
        .collect::<Vec<OsString>>();
    let mut command = Command::new("git");
    command
        .current_dir(directory)
        .args(["-c", "user.name=Codex Tests"])
        .args(["-c", "user.email=codex-tests@example.com"])
        .args(&args);
    scrub_non_inheritable_env_vars(&mut command);
    let output = command.output().expect("run git command");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_stdout<I, S>(directory: &Path, args: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let env = None;
    crate::operations::run_git_for_stdout(directory, args, env).expect("read git output")
}

fn add_worktree(repository: &Path, branch: &str, path: &Path) {
    git(
        repository,
        [
            OsStr::new("worktree"),
            OsStr::new("add"),
            OsStr::new("-b"),
            OsStr::new(branch),
            path.as_os_str(),
        ],
    );
}

fn init_repository() -> (TempDir, PathBuf) {
    init_repository_named(OsStr::new("repository"))
}

fn init_repository_named(name: &OsStr) -> (TempDir, PathBuf) {
    let fixture = TempDir::new().expect("create fixture directory");
    let repository = fixture.path().join(name);
    std::fs::create_dir(&repository).expect("create repository directory");
    git(&repository, ["init", "-b", "main"]);
    std::fs::write(repository.join("tracked.txt"), "tracked\n").expect("write tracked file");
    git(&repository, ["add", "tracked.txt"]);
    git(&repository, ["commit", "-m", "initial"]);
    (fixture, repository)
}

fn absolute(path: &Path) -> AbsolutePathBuf {
    AbsolutePathBuf::from_absolute_path_checked(path).expect("absolute fixture path")
}

fn expected_worktree(repository: &Path, name: &str) -> GitWorktree {
    let primary_checkout = repository
        .canonicalize()
        .expect("canonical repository path");
    GitWorktree {
        path: absolute(&primary_checkout.join(".codex/worktrees").join(name)),
        primary_checkout: absolute(&primary_checkout),
    }
}

fn assert_created_from(repository: &Path, name: &str, expected_tip: &str) -> GitWorktree {
    let actual = resolve_or_create_worktree(repository, name).expect("create worktree");
    assert_eq!(actual, expected_worktree(repository, name));
    assert_eq!(
        git_stdout(
            repository,
            [
                "rev-parse",
                "--verify",
                &format!("refs/heads/{name}^{{commit}}")
            ],
        ),
        expected_tip
    );
    actual
}

fn commit(repository: &Path, contents: &str, message: &str) -> String {
    std::fs::write(repository.join("tracked.txt"), contents).expect("update tracked file");
    git(repository, ["add", "tracked.txt"]);
    git(repository, ["commit", "-m", message]);
    git_stdout(repository, ["rev-parse", "--verify", "HEAD^{commit}"])
}

fn registered_worktree_paths(repository: &Path) -> Vec<AbsolutePathBuf> {
    let git_env = [(OsString::from("LC_ALL"), OsString::from("C"))];
    parse_worktree_list_with_fallback(
        run_git_for_stdout_bytes(
            repository,
            ["worktree", "list", "--porcelain", "-z"],
            Some(&git_env),
        ),
        || {
            run_git_for_stdout_bytes(
                repository,
                ["worktree", "list", "--porcelain"],
                Some(&git_env),
            )
        },
    )
    .expect("parse worktrees")
    .into_iter()
    .map(|record| record.path)
    .collect()
}

#[test]
fn reuses_registered_worktree_with_space() {
    let (fixture, repository) = init_repository();
    let linked = fixture.path().join("linked worktree");
    add_worktree(&repository, "feature-one", &linked);
    let primary_checkout = repository
        .canonicalize()
        .expect("canonical repository path");
    let linked = linked
        .canonicalize()
        .expect("canonical linked worktree path");
    let actual = resolve_or_create_worktree(&repository, "feature-one").expect("reuse worktree");
    assert_eq!(
        actual,
        GitWorktree {
            path: absolute(&linked),
            primary_checkout: absolute(&primary_checkout),
        }
    );
    assert_eq!(actual.path(), linked);
}

#[test]
fn creates_worktree_for_existing_unattached_branch_with_slash() {
    let (_fixture, repository) = init_repository();
    let tip = git_stdout(&repository, ["rev-parse", "--verify", "HEAD^{commit}"]);
    git(&repository, ["branch", "team/feature"]);
    let worktree = assert_created_from(&repository, "team/feature", &tip);
    assert_eq!(
        git_stdout(worktree.path(), ["symbolic-ref", "--quiet", "HEAD"]),
        "refs/heads/team/feature"
    );
}

#[test]
fn rejects_case_aliases_without_creating_a_second_worktree() {
    let (fixture, repository) = init_repository();
    let linked = fixture.path().join("uppercase-worktree");
    add_worktree(&repository, "Foo", &linked);
    let linked = absolute(&linked.canonicalize().expect("canonical linked worktree"));
    assert_eq!(
        resolve_or_create_worktree(&repository, "Foo").expect("resolve exact branch name"),
        GitWorktree {
            path: linked,
            primary_checkout: absolute(
                &repository
                    .canonicalize()
                    .expect("canonical repository path")
            ),
        }
    );
    let local_refs = git_stdout(
        &repository,
        ["for-each-ref", "--format=%(refname)", "refs/heads/"],
    );
    assert!(
        local_refs
            .lines()
            .any(|reference| reference == "refs/heads/Foo")
    );
    assert!(
        !local_refs
            .lines()
            .any(|reference| reference == "refs/heads/foo")
    );
    git(&repository, ["pack-refs", "--all"]);
    let paths_before = registered_worktree_paths(&repository);

    let error =
        resolve_or_create_worktree(&repository, "foo").expect_err("reject packed case alias");
    let GitToolingError::InvalidWorktreeName { name } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(name, "foo");
    assert_eq!(registered_worktree_paths(&repository), paths_before);
    assert_eq!(repository.join(".codex/worktrees/foo").exists(), false);
}

#[test]
fn rejects_exact_branch_when_a_case_alias_also_exists() {
    let (fixture, repository) = init_repository();
    let linked = fixture.path().join("uppercase-worktree");
    add_worktree(&repository, "Foo", &linked);
    git(&repository, ["pack-refs", "--all"]);
    let tip = git_stdout(&repository, ["rev-parse", "--verify", "HEAD^{commit}"]);
    git(&repository, ["update-ref", "refs/heads/foo", &tip]);
    let lowercase_linked = fixture.path().join("lowercase-worktree");
    git(
        &repository,
        [
            OsStr::new("worktree"),
            OsStr::new("add"),
            lowercase_linked.as_os_str(),
            OsStr::new("foo"),
        ],
    );
    let paths_before = registered_worktree_paths(&repository);

    let error = resolve_or_create_worktree(&repository, "foo")
        .expect_err("reject exact branch with case alias");
    let GitToolingError::InvalidWorktreeName { name } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(name, "foo");
    assert_eq!(registered_worktree_paths(&repository), paths_before);
    assert_eq!(repository.join(".codex/worktrees/foo").exists(), false);
}

#[test]
fn rejects_case_aliased_branch_prefix_after_packing_refs() {
    let (fixture, repository) = init_repository();
    let linked = fixture.path().join("uppercase-worktree");
    add_worktree(&repository, "Foo", &linked);
    git(&repository, ["pack-refs", "--all"]);
    let paths_before = registered_worktree_paths(&repository);

    let error = resolve_or_create_worktree(&repository, "foo/bar")
        .expect_err("reject case-aliased packed prefix");
    let GitToolingError::InvalidWorktreeName { name } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(name, "foo/bar");
    assert_eq!(registered_worktree_paths(&repository), paths_before);
    assert_eq!(repository.join(".codex/worktrees/foo/bar").exists(), false);
}

#[test]
fn rejects_unicode_aliases_after_packing_refs() {
    for (existing, requested) in [("É", "é"), ("café", "cafe\u{301}"), ("I", "ı")] {
        let (_fixture, repository) = init_repository();
        git(&repository, ["branch", existing]);
        git(&repository, ["pack-refs", "--all"]);
        let paths_before = registered_worktree_paths(&repository);

        let error = resolve_or_create_worktree(&repository, requested)
            .expect_err("reject Unicode branch alias");
        let GitToolingError::InvalidWorktreeName { name } = error else {
            panic!("unexpected error: {error:?}");
        };
        assert_eq!(name, requested);
        assert_eq!(registered_worktree_paths(&repository), paths_before);
        assert_eq!(
            repository.join(".codex/worktrees").join(requested).exists(),
            false
        );
    }
}

#[test]
fn rejects_branch_inventory_warnings_before_mutation() {
    let (_fixture, repository) = init_repository();
    std::fs::write(repository.join(".git/refs/heads/Foo"), "broken\n").expect("write broken ref");
    let paths_before = registered_worktree_paths(&repository);

    let error = resolve_or_create_worktree(&repository, "foo")
        .expect_err("reject branch inventory warning");
    assert!(matches!(
        error,
        GitToolingError::Io(source) if source.kind() == std::io::ErrorKind::InvalidData
    ));
    assert_eq!(registered_worktree_paths(&repository), paths_before);
    assert_eq!(repository.join(".codex/worktrees/foo").exists(), false);
}

#[cfg(unix)]
#[test]
fn rejects_non_utf8_branch_inventory_before_mutation() {
    use std::io::Write;

    let (_fixture, repository) = init_repository();
    git(&repository, ["pack-refs", "--all"]);
    let tip = git_stdout(&repository, ["rev-parse", "--verify", "HEAD^{commit}"]);
    let mut packed_refs = std::fs::OpenOptions::new()
        .append(true)
        .open(repository.join(".git/packed-refs"))
        .expect("open packed refs");
    let mut packed_ref = tip.into_bytes();
    packed_ref.extend_from_slice(b" refs/heads/Foo/\xff\n");
    packed_refs
        .write_all(&packed_ref)
        .expect("write non-UTF-8 packed ref");
    let paths_before = registered_worktree_paths(&repository);

    let error = resolve_or_create_worktree(&repository, "foo")
        .expect_err("reject non-UTF-8 branch inventory");
    assert!(matches!(
        error,
        GitToolingError::Io(source) if source.kind() == std::io::ErrorKind::InvalidData
    ));
    assert_eq!(registered_worktree_paths(&repository), paths_before);
    assert_eq!(repository.join(".codex/worktrees/foo").exists(), false);
}

#[test]
fn creates_sibling_branch_under_existing_prefix_directory() {
    let (_fixture, repository) = init_repository();
    git(&repository, ["branch", "team/one"]);
    let tip = git_stdout(&repository, ["rev-parse", "--verify", "HEAD^{commit}"]);

    assert_created_from(&repository, "team/two", &tip);
}

#[test]
fn new_branch_prefers_origin_head_over_newer_local_main() {
    let (_fixture, repository) = init_repository();
    let remote_tip = git_stdout(&repository, ["rev-parse", "--verify", "HEAD^{commit}"]);
    git(
        &repository,
        ["update-ref", "refs/remotes/origin/trunk", &remote_tip],
    );
    git(
        &repository,
        [
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/trunk",
        ],
    );
    let main_tip = commit(&repository, "newer main\n", "advance main");
    assert_ne!(remote_tip, main_tip);
    assert_created_from(&repository, "from-origin", &remote_tip);
}

#[test]
fn new_branch_uses_local_main_then_master_then_head() {
    {
        let (_fixture, repository) = init_repository();
        let master_tip = git_stdout(&repository, ["rev-parse", "--verify", "HEAD^{commit}"]);
        git(&repository, ["branch", "master"]);
        let main_tip = commit(&repository, "newer main\n", "advance main");
        git(&repository, ["checkout", "-b", "current"]);
        let head_tip = commit(&repository, "current head\n", "advance current");
        assert_ne!(master_tip, main_tip);
        assert_ne!(main_tip, head_tip);
        assert_ne!(master_tip, head_tip);
        assert_eq!(
            ref_resolves_to_commit(&repository, "refs/remotes/origin/HEAD")
                .expect("check origin HEAD"),
            false
        );
        assert_created_from(&repository, "from-main", &main_tip);
    }
    {
        let (_fixture, repository) = init_repository();
        let master_tip = git_stdout(&repository, ["rev-parse", "--verify", "HEAD^{commit}"]);
        git(&repository, ["branch", "master"]);
        git(&repository, ["checkout", "-b", "current"]);
        git(&repository, ["branch", "-D", "main"]);
        let head_tip = commit(&repository, "current head\n", "advance current");
        assert_ne!(master_tip, head_tip);
        assert_created_from(&repository, "from-master", &master_tip);
    }
    {
        let (_fixture, repository) = init_repository();
        git(&repository, ["checkout", "-b", "current"]);
        git(&repository, ["branch", "-D", "main"]);
        let head_tip = commit(&repository, "current head\n", "advance current");
        assert_created_from(&repository, "from-head", &head_tip);
    }
}

#[test]
fn rejects_unborn_repository_without_creating_branch_or_worktree() {
    let fixture = TempDir::new().expect("create fixture directory");
    let repository = fixture.path().join("repository");
    std::fs::create_dir(&repository).expect("create repository directory");
    git(&repository, ["init", "-b", "current"]);
    let expected = expected_worktree(&repository, "feature");
    let error = resolve_or_create_worktree(&repository, "feature")
        .expect_err("reject repository without base");
    let GitToolingError::WorktreeBaseNotFound { path, name } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!((path, name), (expected.path.clone(), "feature".to_string()));
    assert_eq!(
        ref_resolves_to_commit(&repository, "refs/heads/feature").expect("check feature ref"),
        false
    );
    assert_eq!(
        expected.path.try_exists().expect("check target path"),
        false
    );
    assert_eq!(registered_worktree_paths(&repository).len(), 1);
}

#[test]
fn removes_clean_worktree_without_deleting_branch() {
    let (_fixture, repository) = init_repository();
    let tip = git_stdout(&repository, ["rev-parse", "--verify", "HEAD^{commit}"]);
    let worktree = assert_created_from(&repository, "removable", &tip);
    let expected_primary = absolute(
        &repository
            .canonicalize()
            .expect("canonical repository path"),
    );
    remove_worktree(&worktree).expect("remove clean worktree");
    assert_eq!(
        worktree.path.try_exists().expect("check worktree path"),
        false
    );
    assert_eq!(
        registered_worktree_paths(&repository),
        vec![expected_primary]
    );
    assert_eq!(
        git_stdout(
            &repository,
            ["rev-parse", "--verify", "refs/heads/removable^{commit}"],
        ),
        tip
    );
}

#[test]
fn remove_worktree_relocates_process_cwd_before_removal() {
    if let Some(path) = std::env::var_os(REMOVE_CHILD_PATH_ENV) {
        let primary_checkout =
            std::env::var_os(REMOVE_CHILD_PRIMARY_ENV).expect("child primary checkout path");
        let worktree = GitWorktree {
            path: absolute(Path::new(&path)),
            primary_checkout: absolute(Path::new(&primary_checkout)),
        };
        remove_worktree(&worktree).expect("remove worktree from child cwd");
        assert_eq!(
            absolute(&std::env::current_dir().expect("child current directory")),
            worktree.primary_checkout
        );
        return;
    }

    for (name, nested) in [("cwd-root", false), ("cwd-nested", true)] {
        let (_fixture, repository) = init_repository();
        let tip = git_stdout(&repository, ["rev-parse", "--verify", "HEAD^{commit}"]);
        let worktree = assert_created_from(&repository, name, &tip);
        let child_cwd = if nested {
            let nested = worktree.path.join("nested");
            std::fs::create_dir(&nested).expect("create nested child cwd");
            nested
        } else {
            worktree.path.clone()
        };
        let mut command = Command::new(std::env::current_exe().expect("current test executable"));
        command
            .args([
                "--exact",
                "worktree::tests::remove_worktree_relocates_process_cwd_before_removal",
                "--nocapture",
            ])
            .current_dir(child_cwd)
            .env(REMOVE_CHILD_PATH_ENV, worktree.path.as_os_str())
            .env(
                REMOVE_CHILD_PRIMARY_ENV,
                worktree.primary_checkout.as_os_str(),
            );
        scrub_non_inheritable_env_vars(&mut command);
        let output = command.output().expect("run removal child");
        assert!(
            output.status.success(),
            "removal child failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            registered_worktree_paths(&repository),
            vec![worktree.primary_checkout]
        );
    }
}

#[test]
fn canonical_paths_drive_cwd_relocation() {
    let fixture = TempDir::new().expect("create fixture directory");
    let worktree = GitWorktree {
        path: absolute(&fixture.path().join("junction")),
        primary_checkout: absolute(&fixture.path().join("primary")),
    };
    let current_dir = worktree.path.join("nested");
    let canonical_worktree = fixture.path().join("physical-worktree");
    let canonical_current_dir = canonical_worktree.join("nested");
    let mut relocated_to = None;
    let mut remove_called = false;

    remove_worktree_with(
        &worktree,
        &current_dir,
        |path| {
            if path == current_dir.as_path() {
                Ok(canonical_current_dir.clone())
            } else if path == worktree.path() {
                Ok(canonical_worktree.clone())
            } else {
                panic!("unexpected path: {}", path.display());
            }
        },
        |path| {
            relocated_to = Some(path.to_path_buf());
            Ok(())
        },
        || {
            remove_called = true;
            Ok(())
        },
    )
    .expect("remove after relocating aliased cwd");

    assert_eq!(
        (relocated_to, remove_called),
        (
            Some(worktree.primary_checkout.as_path().to_path_buf()),
            true
        )
    );
}

#[test]
fn refuses_to_run_remove_when_process_cwd_cannot_move() {
    let fixture = TempDir::new().expect("create fixture directory");
    let worktree = GitWorktree {
        path: absolute(&fixture.path().join("worktree")),
        primary_checkout: absolute(&fixture.path().join("primary")),
    };
    let current_dir = worktree.path.join("nested");
    std::fs::create_dir_all(&current_dir).expect("create worktree cwd");
    std::fs::create_dir(&worktree.primary_checkout).expect("create primary checkout");
    let mut remove_called = false;
    let error = remove_worktree_with(
        &worktree,
        &current_dir,
        |path: &Path| std::fs::canonicalize(path),
        |_| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
        || {
            remove_called = true;
            Ok(())
        },
    )
    .expect_err("reject failed cwd move");
    let GitToolingError::Io(source) = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(
        (source.kind(), remove_called),
        (std::io::ErrorKind::PermissionDenied, false)
    );
}

#[test]
fn refuses_to_remove_dirty_worktree_without_mutation() {
    let (_fixture, repository) = init_repository();
    let tip = git_stdout(&repository, ["rev-parse", "--verify", "HEAD^{commit}"]);
    let worktree = assert_created_from(&repository, "dirty", &tip);
    let changed = worktree.path.join("tracked.txt");
    std::fs::write(&changed, "dirty\n").expect("modify linked worktree");
    let expected_paths = vec![
        absolute(
            &repository
                .canonicalize()
                .expect("canonical repository path"),
        ),
        worktree.path.clone(),
    ];

    let error = remove_worktree(&worktree).expect_err("refuse dirty worktree");

    assert!(matches!(error, GitToolingError::GitCommand { .. }));
    assert_eq!(registered_worktree_paths(&repository), expected_paths);
    assert_eq!(
        std::fs::read_to_string(changed).expect("read dirty contents"),
        "dirty\n"
    );
    assert_eq!(
        git_stdout(
            &repository,
            ["rev-parse", "--verify", "refs/heads/dirty^{commit}"],
        ),
        tip
    );
}

#[test]
fn rejects_branch_in_primary_worktree() {
    let (_fixture, repository) = if cfg!(unix) {
        init_repository_named(OsStr::new("repository "))
    } else {
        init_repository()
    };
    let expected_path = absolute(
        &repository
            .canonicalize()
            .expect("canonical repository path"),
    );
    let error = resolve_or_create_worktree(&repository, "main").expect_err("reject primary branch");
    let GitToolingError::WorktreeInPrimaryCheckout { name, path } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!((name, path), ("main".to_string(), expected_path));
}

#[test]
fn rejects_invalid_or_normalized_worktree_name_before_creating_codex_directory() {
    let (_fixture, repository) = init_repository();
    let result = resolve_or_create_worktree(&repository, "../escape");
    assert!(matches!(result, Err(GitToolingError::GitCommand { .. })));
    git(&repository, ["checkout", "-b", "previous"]);
    git(&repository, ["checkout", "main"]);
    let error = resolve_or_create_worktree(&repository, "@{-1}")
        .expect_err("reject normalized branch shorthand");
    let GitToolingError::InvalidWorktreeName { name } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(name, "@{-1}");
    assert_eq!(repository.join(".codex").exists(), false);
}

#[test]
fn rejects_occupied_worktree_targets_without_mutation() {
    let (_fixture, repository) = init_repository();
    let primary_checkout = repository
        .canonicalize()
        .expect("canonical repository path");
    let target = repository.join(".codex/worktrees/feature-two");
    std::fs::create_dir_all(&target).expect("create occupied target");
    let sentinel = target.join("sentinel.txt");
    std::fs::write(&sentinel, "preserve me\n").expect("write sentinel");
    let expected_path = absolute(&target.canonicalize().expect("canonical occupied target"));
    let error =
        resolve_or_create_worktree(&repository, "feature-two").expect_err("reject occupied path");
    let GitToolingError::WorktreePathOccupied { path } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(path, expected_path);
    assert_eq!(
        std::fs::read_to_string(sentinel).expect("read sentinel"),
        "preserve me\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let target = repository.join(".codex/worktrees/feature-symlink");
        let missing_destination = repository.join("missing-destination");
        symlink(&missing_destination, &target).expect("create dangling symlink");
        let expected_path = absolute(&primary_checkout.join(".codex/worktrees/feature-symlink"));
        let error = resolve_or_create_worktree(&repository, "feature-symlink")
            .expect_err("reject dangling symlink");
        let GitToolingError::WorktreePathOccupied { path } = error else {
            panic!("unexpected error: {error:?}");
        };
        assert_eq!(path, expected_path);
        assert_eq!(
            std::fs::read_link(target).expect("read dangling symlink"),
            missing_destination
        );
    }
}

#[cfg(unix)]
#[test]
fn rejects_symlinked_worktree_ancestors() {
    use std::os::unix::fs::symlink;
    let (fixture, repository) = init_repository();
    let primary_checkout = repository
        .canonicalize()
        .expect("canonical repository path");
    let external = fixture.path().join("external");
    let worktrees = repository.join(".codex/worktrees");
    std::fs::create_dir_all(worktrees.parent().expect("worktrees parent"))
        .expect("create codex directory");
    std::fs::create_dir(&external).expect("create external directory");
    symlink(&external, &worktrees).expect("symlink worktrees directory");
    let error = resolve_or_create_worktree(&repository, "missing-feature")
        .expect_err("reject symlinked worktrees directory");
    let GitToolingError::InvalidWorktreeAncestor { path } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(path, absolute(&primary_checkout.join(".codex/worktrees")));

    std::fs::remove_file(&worktrees).expect("remove worktrees symlink");
    std::fs::create_dir(&worktrees).expect("create worktrees directory");
    let name_ancestor = worktrees.join("team");
    symlink(&external, &name_ancestor).expect("symlink name ancestor");
    let error = resolve_or_create_worktree(&repository, "team/feature")
        .expect_err("reject symlinked name ancestor");
    let GitToolingError::InvalidWorktreeAncestor { path } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(
        path,
        absolute(&primary_checkout.join(".codex/worktrees/team"))
    );
}

#[test]
fn rejects_non_repository_for_worktree_resolution() {
    let directory = TempDir::new().expect("create non-repository directory");
    let error = resolve_or_create_worktree(directory.path(), "feature-three")
        .expect_err("reject non-repository");
    let GitToolingError::NotAGitRepository { path } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(path, directory.path());
}

#[test]
fn rejects_registered_worktree_whose_directory_is_missing() {
    let (fixture, repository) = init_repository();
    let linked = fixture.path().join("missing-linked-worktree");
    add_worktree(&repository, "missing-feature", &linked);
    let expected_path = absolute(
        &linked
            .canonicalize()
            .expect("canonical linked worktree path"),
    );
    assert!(linked.starts_with(fixture.path()));
    assert_ne!(linked, fixture.path());
    std::fs::remove_dir_all(&linked).expect("remove linked worktree fixture");
    for replacement in ["directory", "file"] {
        if replacement == "directory" {
            std::fs::create_dir(&linked).expect("replace worktree with directory");
        } else {
            std::fs::write(&linked, "replacement\n").expect("replace worktree with file");
        }
        let error = resolve_or_create_worktree(&repository, "missing-feature")
            .expect_err("reject prunable registered worktree");
        let GitToolingError::RegisteredWorktreeMissing { path } = error else {
            panic!("unexpected error: {error:?}");
        };
        assert_eq!(path, expected_path);
        if linked.is_dir() {
            std::fs::remove_dir(&linked).expect("remove replacement directory");
        } else {
            std::fs::remove_file(&linked).expect("remove replacement file");
        }
    }
}

#[test]
fn rejects_duplicate_worktrees_for_branch() {
    let (fixture, repository) = init_repository();
    git(&repository, ["branch", "duplicate-feature"]);
    let paths = [
        fixture.path().join("duplicate-one"),
        fixture.path().join("duplicate-two"),
    ];
    for path in &paths {
        git(
            &repository,
            [
                OsStr::new("worktree"),
                OsStr::new("add"),
                OsStr::new("--force"),
                path.as_os_str(),
                OsStr::new("duplicate-feature"),
            ],
        );
    }
    let expected_paths = paths
        .iter()
        .map(|path| absolute(&path.canonicalize().expect("canonical worktree path")))
        .collect();
    let error = resolve_or_create_worktree(&repository, "duplicate-feature")
        .expect_err("reject duplicate worktrees");
    let GitToolingError::MultipleWorktreesForBranch { name, paths } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(
        (name, paths),
        ("duplicate-feature".to_string(), expected_paths)
    );
}

#[test]
fn rejects_malformed_worktree_porcelain() {
    let malformed_outputs = [
        &b""[..],
        &b"HEAD 0123456789012345678901234567890123456789\0\0"[..],
        &b"worktree relative/path\0HEAD 0123456789012345678901234567890123456789\0\0"[..],
        &b"worktree /tmp/repository\0HEAD 0123456789012345678901234567890123456789\0"[..],
    ];
    for output in malformed_outputs {
        assert!(matches!(
            parse_worktree_list(output),
            Err(GitToolingError::MalformedWorktreeList)
        ));
    }
    let mut short_head = b"worktree ".to_vec();
    let absolute_path: &[u8] = if cfg!(windows) {
        br"C:\tmp\repository"
    } else {
        b"/tmp/repository"
    };
    short_head.extend_from_slice(absolute_path);
    short_head.extend_from_slice(b"\0HEAD 0\0branch refs/heads/topic\0\0");
    assert!(matches!(
        parse_worktree_list(&short_head),
        Err(GitToolingError::MalformedWorktreeList)
    ));
}

#[test]
fn parses_legacy_fallback_with_c_quoted_paths() {
    let (encoded, decoded): (&[u8], &[u8]) = if cfg!(windows) {
        (
            br#""C:\\tmp\\space \"quote\" back\\slash new\nline""#,
            b"C:\\tmp\\space \"quote\" back\\slash new\nline",
        )
    } else {
        (
            br#""/tmp/space \"quote\" back\\slash new\nline""#,
            b"/tmp/space \"quote\" back\\slash new\nline",
        )
    };
    let mut output = b"worktree ".to_vec();
    output.extend_from_slice(encoded);
    output.extend_from_slice(
        b"\nHEAD 0123456789012345678901234567890123456789\nbranch refs/heads/topic\n\n",
    );
    let status = Command::new("git")
        .arg("-Q")
        .output()
        .expect("run unsupported git option")
        .status;
    assert_eq!(status.code(), Some(129));
    let error = GitToolingError::GitCommand {
        command: "git worktree list --porcelain -z".to_string(),
        status,
        stderr: "error: unknown switch `z'".to_string(),
    };
    assert_eq!(
        parse_worktree_list_with_fallback(Err(error), || Ok(output))
            .expect("parse legacy fallback"),
        vec![WorktreeRecord {
            path: absolute_path_from_bytes(decoded).expect("absolute decoded path"),
            branch: Some(b"refs/heads/topic".to_vec()),
            prunable: false,
        }]
    );
}

#[test]
fn rejects_ambiguous_legacy_worktree_porcelain() {
    assert!(matches!(
        parse_legacy_worktree_list(
            b"worktree \"/tmp/new\nline\"\nHEAD 0123456789012345678901234567890123456789\nbranch refs/heads/topic\n\n"
        ),
        Err(GitToolingError::MalformedWorktreeList)
    ));
}

#[cfg(unix)]
#[test]
fn preserves_non_utf8_worktree_path_from_porcelain() {
    use std::os::unix::ffi::OsStringExt;
    let mut output = b"worktree /tmp/non-utf8-".to_vec();
    output.extend_from_slice(&[0xff]);
    output.extend_from_slice(
        b"\0HEAD 0123456789012345678901234567890123456789\0branch refs/heads/topic\0\0",
    );
    let mut expected_path = b"/tmp/non-utf8-".to_vec();
    expected_path.push(0xff);
    let expected = vec![WorktreeRecord {
        path: absolute(PathBuf::from(OsString::from_vec(expected_path)).as_path()),
        branch: Some(b"refs/heads/topic".to_vec()),
        prunable: false,
    }];
    assert_eq!(
        parse_worktree_list(&output).expect("parse worktree list"),
        expected
    );
}
