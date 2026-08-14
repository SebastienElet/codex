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

#[test]
fn reuses_registered_worktree_with_space() {
    let (fixture, repository) = init_repository();
    let linked = fixture.path().join("linked worktree");
    add_worktree(&repository, "feature-one", &linked);
    let primary_checkout = repository.canonicalize().expect("canonical repository path");
    let linked = linked.canonicalize().expect("canonical linked worktree path");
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
fn rejects_branch_in_primary_worktree() {
    let (_fixture, repository) = if cfg!(unix) {
        init_repository_named(OsStr::new("repository "))
    } else {
        init_repository()
    };
    let expected_path = absolute(&repository.canonicalize().expect("canonical repository path"));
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
    let primary_checkout = repository.canonicalize().expect("canonical repository path");
    let error = resolve_or_create_worktree(&repository, "feature-three")
        .expect_err("report unregistered worktree");
    let GitToolingError::WorktreeBaseNotFound { path, name } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(
        (path, name),
        (
            absolute(&primary_checkout.join(".codex/worktrees/feature-three")),
            "feature-three".to_string(),
        )
    );
    assert!(!repository.join(".codex").exists());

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
    let primary_checkout = repository.canonicalize().expect("canonical repository path");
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
    let expected_path = absolute(&linked.canonicalize().expect("canonical linked worktree path"));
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
    let paths = [fixture.path().join("duplicate-one"), fixture.path().join("duplicate-two")];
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
    assert_eq!((name, paths), ("duplicate-feature".to_string(), expected_paths));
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
