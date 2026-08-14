use std::borrow::Cow;
use std::ffi::OsString;
use std::path::Path;
use std::path::PathBuf;

use codex_utils_absolute_path::AbsolutePathBuf;
use gix::bstr::ByteSlice;
use unicase::UniCase;

use crate::GitToolingError;
use crate::operations::ensure_git_repository;
use crate::operations::resolve_head;
use crate::operations::resolve_repository_root;
use crate::operations::run_git_for_status;
use crate::operations::run_git_for_stdout_bytes;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitWorktree {
    path: AbsolutePathBuf,
    primary_checkout: AbsolutePathBuf,
}

impl GitWorktree {
    pub fn path(&self) -> &Path {
        self.path.as_path()
    }
}

pub fn resolve_or_create_worktree(
    repo_path: &Path,
    name: &str,
) -> Result<GitWorktree, GitToolingError> {
    ensure_git_repository(repo_path)?;
    let repository_root = resolve_repository_root(repo_path)?;
    let env = None;
    let validated_name = run_git_for_stdout_bytes(
        &repository_root,
        ["check-ref-format", "--branch", name],
        env,
    )?;
    validated_name
        .strip_suffix(b"\n")
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .filter(|validated_name| *validated_name == name.as_bytes())
        .ok_or_else(|| GitToolingError::InvalidWorktreeName {
            name: name.to_string(),
        })?;
    let git_env = [(OsString::from("LC_ALL"), OsString::from("C"))];
    let records = parse_worktree_list_with_fallback(
        run_git_for_stdout_bytes(
            &repository_root,
            ["worktree", "list", "--porcelain", "-z"],
            Some(&git_env),
        ),
        || {
            run_git_for_stdout_bytes(
                &repository_root,
                ["worktree", "list", "--porcelain"],
                Some(&git_env),
            )
        },
    )?;
    let primary_checkout = records
        .first()
        .ok_or(GitToolingError::MalformedWorktreeList)?
        .path
        .clone();
    let requested_branch = format!("refs/heads/{name}");
    let requested_components = name
        .split('/')
        .map(branch_component_keys)
        .collect::<Vec<_>>();
    let mut exact_branch_exists = false;
    let mut branch_conflict_exists = false;
    let local_branches = run_git_for_stdout_bytes(
        &primary_checkout,
        ["for-each-ref", "--format=%(refname)", "refs/heads/"],
        env,
    )?;
    for reference in local_branches
        .split(|byte| *byte == b'\n')
        .filter(|reference| !reference.is_empty())
    {
        if reference == requested_branch.as_bytes() {
            exact_branch_exists = true;
            continue;
        }
        let existing_name = reference
            .strip_prefix(b"refs/heads/")
            .ok_or(std::io::Error::from(std::io::ErrorKind::InvalidData))?;
        let existing_name = std::str::from_utf8(existing_name).map_err(|source| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, source)
        })?;
        let existing_components = existing_name
            .split('/')
            .map(branch_component_keys)
            .collect::<Vec<_>>();
        if existing_components
            .iter()
            .zip(&requested_components)
            .all(|(existing, requested)| {
                existing.0 == requested.0 || existing.1 == requested.1
            })
        {
            branch_conflict_exists = true;
        }
    }
    if branch_conflict_exists {
        return Err(GitToolingError::InvalidWorktreeName {
            name: name.to_string(),
        });
    }
    let branch_resolves = ref_resolves_to_commit(&primary_checkout, &requested_branch)?;
    if exact_branch_exists != branch_resolves {
        return Err(GitToolingError::InvalidWorktreeName {
            name: name.to_string(),
        });
    }
    let matching = records
        .iter()
        .enumerate()
        .filter(|(_, record)| record.branch.as_deref() == Some(requested_branch.as_bytes()))
        .collect::<Vec<_>>();
    if matching.len() > 1 {
        return Err(GitToolingError::MultipleWorktreesForBranch {
            name: name.to_string(),
            paths: matching
                .iter()
                .map(|(_, record)| record.path.clone())
                .collect(),
        });
    }
    if let Some((index, record)) = matching.first() {
        if *index == 0 {
            return Err(GitToolingError::WorktreeInPrimaryCheckout {
                name: name.to_string(),
                path: primary_checkout,
            });
        }
        if record.prunable || !record.path.try_exists()? {
            return Err(GitToolingError::RegisteredWorktreeMissing {
                path: record.path.clone(),
            });
        }
        return Ok(GitWorktree {
            path: record.path.clone(),
            primary_checkout,
        });
    }
    let target = primary_checkout.join(".codex/worktrees").join(name);
    let mut ancestor = target.parent();
    while let Some(path) = ancestor {
        if path == primary_checkout {
            break;
        }
        match std::fs::symlink_metadata(path.as_path()) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err(GitToolingError::InvalidWorktreeAncestor { path }),
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(source.into()),
        }
        ancestor = path.parent();
    }
    match std::fs::symlink_metadata(target.as_path()) {
        Ok(_) => return Err(GitToolingError::WorktreePathOccupied { path: target }),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => return Err(source.into()),
    }
    if branch_resolves {
        run_git_for_status(
            &primary_checkout,
            [
                OsString::from("worktree"),
                OsString::from("add"),
                target.as_os_str().to_os_string(),
                OsString::from(name),
            ],
            env,
        )?;
    } else {
        let mut base = None;
        for candidate in [
            "refs/remotes/origin/HEAD",
            "refs/heads/main",
            "refs/heads/master",
        ] {
            if ref_resolves_to_commit(&primary_checkout, candidate)? {
                base = Some(candidate.to_string());
                break;
            }
        }
        let base = match base {
            Some(base) => base,
            None => resolve_head(&primary_checkout)?.ok_or_else(|| {
                GitToolingError::WorktreeBaseNotFound {
                    path: target.clone(),
                    name: name.to_string(),
                }
            })?,
        };
        run_git_for_status(
            &primary_checkout,
            [
                OsString::from("worktree"),
                OsString::from("add"),
                OsString::from("-b"),
                OsString::from(name),
                target.as_os_str().to_os_string(),
                OsString::from(base),
            ],
            env,
        )?;
    }
    Ok(GitWorktree {
        path: target,
        primary_checkout,
    })
}

fn branch_component_keys(component: &str) -> (String, String) {
    let normalized = gix::utils::str::precompose(Cow::Borrowed(component));
    let folded = UniCase::new(normalized.as_ref()).to_folded_case();
    let uppercased = normalized.chars().flat_map(char::to_uppercase).collect();
    (
        gix::utils::str::precompose(Cow::Owned(folded)).into_owned(),
        gix::utils::str::precompose(Cow::Owned(uppercased)).into_owned(),
    )
}

pub fn remove_worktree(worktree: &GitWorktree) -> Result<(), GitToolingError> {
    let current_dir = std::env::current_dir()?;
    let env = None;
    remove_worktree_with(
        worktree,
        &current_dir,
        |path: &Path| std::fs::canonicalize(path),
        |path: &Path| std::env::set_current_dir(path),
        || {
            run_git_for_status(
                &worktree.primary_checkout,
                [
                    OsString::from("worktree"),
                    OsString::from("remove"),
                    worktree.path.as_os_str().to_os_string(),
                ],
                env,
            )
        },
    )
}

fn remove_worktree_with<Canonicalize, SetCurrentDir, Remove>(
    worktree: &GitWorktree,
    current_dir: &Path,
    mut canonicalize: Canonicalize,
    set_current_dir: SetCurrentDir,
    remove: Remove,
) -> Result<(), GitToolingError>
where
    Canonicalize: FnMut(&Path) -> Result<PathBuf, std::io::Error>,
    SetCurrentDir: FnOnce(&Path) -> Result<(), std::io::Error>,
    Remove: FnOnce() -> Result<(), GitToolingError>,
{
    let current_dir = canonicalize(current_dir)?;
    let worktree_path = canonicalize(worktree.path())?;
    if current_dir.starts_with(worktree_path) {
        set_current_dir(&worktree.primary_checkout)?;
    }
    remove()
}

fn ref_resolves_to_commit(
    repository: &Path,
    reference: &str,
) -> Result<bool, GitToolingError> {
    let env = None;
    match run_git_for_status(
        repository,
        ["show-ref", "--verify", "--quiet", reference],
        env,
    ) {
        Ok(()) => {
            run_git_for_status(
                repository,
                ["rev-parse", "--verify", &format!("{reference}^{{commit}}")],
                env,
            )?;
            Ok(true)
        }
        Err(GitToolingError::GitCommand { status, .. }) if status.code() == Some(1) => Ok(false),
        Err(error) => Err(error),
    }
}

#[derive(Debug, Eq, PartialEq)]
struct WorktreeRecord {
    path: AbsolutePathBuf,
    branch: Option<Vec<u8>>,
    prunable: bool,
}

fn parse_worktree_list(output: &[u8]) -> Result<Vec<WorktreeRecord>, GitToolingError> {
    if output.len() < 2 || !output.ends_with(&[0, 0]) {
        return Err(GitToolingError::MalformedWorktreeList);
    }
    let mut records = Vec::new();
    let mut fields = Vec::new();
    for field in output[..output.len() - 1].split(|byte| *byte == 0) {
        if field.is_empty() {
            if fields.is_empty() {
                return Err(GitToolingError::MalformedWorktreeList);
            }
            records.push(parse_worktree_record(&fields)?);
            fields.clear();
        } else {
            fields.push(field);
        }
    }
    if !fields.is_empty() || records.is_empty() {
        return Err(GitToolingError::MalformedWorktreeList);
    }
    Ok(records)
}

fn parse_worktree_list_with_fallback<F>(
    output: Result<Vec<u8>, GitToolingError>,
    fallback: F,
) -> Result<Vec<WorktreeRecord>, GitToolingError>
where
    F: FnOnce() -> Result<Vec<u8>, GitToolingError>,
{
    match output {
        Ok(output) => parse_worktree_list(&output),
        Err(error) if is_unknown_z_option(&error) => parse_legacy_worktree_list(&fallback()?),
        Err(error) => Err(error),
    }
}

fn is_unknown_z_option(error: &GitToolingError) -> bool {
    matches!(
        error,
        GitToolingError::GitCommand { status, stderr, .. }
            if status.code() == Some(129)
                && stderr.lines().next() == Some("error: unknown switch `z'")
    )
}

fn parse_legacy_worktree_list(output: &[u8]) -> Result<Vec<WorktreeRecord>, GitToolingError> {
    if output.len() < 2 || !output.ends_with(b"\n\n") {
        return Err(GitToolingError::MalformedWorktreeList);
    }
    let mut records = Vec::new();
    let mut fields = Vec::<Vec<u8>>::new();
    for field in output[..output.len() - 1].split(|byte| *byte == b'\n') {
        let field = field.strip_suffix(b"\r").unwrap_or(field);
        if field.is_empty() {
            if fields.is_empty() {
                return Err(GitToolingError::MalformedWorktreeList);
            }
            let field_refs = fields.iter().map(Vec::as_slice).collect::<Vec<_>>();
            records.push(parse_worktree_record(&field_refs)?);
            fields.clear();
        } else if fields.is_empty() {
            let encoded = field
                .strip_prefix(b"worktree ")
                .ok_or(GitToolingError::MalformedWorktreeList)?;
            let (path, consumed) = gix_quote::ansi_c::undo(encoded.as_bstr())
                .map_err(|_| GitToolingError::MalformedWorktreeList)?;
            if consumed != encoded.len() || path.is_empty() {
                return Err(GitToolingError::MalformedWorktreeList);
            }
            let mut decoded = b"worktree ".to_vec();
            decoded.extend_from_slice(&path);
            fields.push(decoded);
        } else {
            fields.push(field.to_vec());
        }
    }
    if !fields.is_empty() || records.is_empty() {
        return Err(GitToolingError::MalformedWorktreeList);
    }
    Ok(records)
}

fn parse_worktree_record(fields: &[&[u8]]) -> Result<WorktreeRecord, GitToolingError> {
    let path = fields
        .first()
        .and_then(|field| field.strip_prefix(b"worktree "))
        .filter(|path| !path.is_empty())
        .ok_or(GitToolingError::MalformedWorktreeList)?;
    let path = absolute_path_from_bytes(path)?;
    let mut head_seen = false;
    let mut branch = None;
    let mut detached_seen = false;
    let mut bare_seen = false;
    let mut locked_seen = false;
    let mut prunable_seen = false;
    for field in &fields[1..] {
        if let Some(head) = field.strip_prefix(b"HEAD ") {
            mark_once(&mut head_seen)?;
            if !matches!(head.len(), 40 | 64) || !head.iter().all(u8::is_ascii_hexdigit)
            {
                return Err(GitToolingError::MalformedWorktreeList);
            }
        } else if let Some(branch_ref) = field.strip_prefix(b"branch ") {
            if branch.is_some()
                || !branch_ref
                    .strip_prefix(b"refs/heads/")
                    .is_some_and(|name| !name.is_empty())
            {
                return Err(GitToolingError::MalformedWorktreeList);
            }
            branch = Some(branch_ref.to_vec());
        } else if *field == b"detached" {
            mark_once(&mut detached_seen)?;
        } else if *field == b"bare" {
            mark_once(&mut bare_seen)?;
        } else if *field == b"locked" || field.starts_with(b"locked ") {
            mark_once(&mut locked_seen)?;
        } else if *field == b"prunable" || field.starts_with(b"prunable ") {
            mark_once(&mut prunable_seen)?;
        } else {
            return Err(GitToolingError::MalformedWorktreeList);
        }
    }
    let valid_checkout = !bare_seen && head_seen && (branch.is_some() != detached_seen);
    let valid_bare = bare_seen && !head_seen && branch.is_none() && !detached_seen;
    if !valid_checkout && !valid_bare {
        return Err(GitToolingError::MalformedWorktreeList);
    }
    Ok(WorktreeRecord {
        path,
        branch,
        prunable: prunable_seen,
    })
}

fn mark_once(seen: &mut bool) -> Result<(), GitToolingError> {
    if std::mem::replace(seen, true) {
        Err(GitToolingError::MalformedWorktreeList)
    } else {
        Ok(())
    }
}

#[cfg(unix)]
fn absolute_path_from_bytes(path: &[u8]) -> Result<AbsolutePathBuf, GitToolingError> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    AbsolutePathBuf::from_absolute_path_checked(PathBuf::from(OsString::from_vec(path.to_vec())))
        .map_err(|_| GitToolingError::MalformedWorktreeList)
}

#[cfg(not(unix))]
fn absolute_path_from_bytes(path: &[u8]) -> Result<AbsolutePathBuf, GitToolingError> {
    let path = std::str::from_utf8(path).map_err(|_| GitToolingError::MalformedWorktreeList)?;
    AbsolutePathBuf::from_absolute_path_checked(PathBuf::from(path))
        .map_err(|_| GitToolingError::MalformedWorktreeList)
}

#[cfg(test)]
#[path = "worktree_tests.rs"]
mod tests;
