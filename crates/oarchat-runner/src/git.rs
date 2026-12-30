use anyhow::{Context, Result, bail};
use oarchat_protocol::{
    PilotBranchRefDto, PilotDiffFileDto, PilotDiffLineDto, PilotFileEntryDto, PilotPrRefDto,
    PilotProjectRefsResponse, PilotProjectWorktreesResponse, PilotWorktreeEntryDto,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;

/// Expands a leading `~` or `~/` against `$HOME` / `%USERPROFILE%`.
pub fn expand_tilde_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return PathBuf::from(home).join(rest);
    }
    if trimmed == "~"
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return PathBuf::from(home);
    }
    PathBuf::from(trimmed)
}

/// Formats an absolute path with a leading `~/` when located under the host user's home directory.
pub fn format_tilde_path(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home_pb = PathBuf::from(home);
        if let Ok(rel) = path.strip_prefix(&home_pb) {
            if rel.as_os_str().is_empty() {
                return "~".to_string();
            }
            return format!("~/{}", rel.display());
        }
    }
    path.display().to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHeadInfo {
    pub branch: Option<String>,
    pub commit_sha: Option<String>,
    pub is_worktree: bool,
}

/// Zero-spawn `.git/HEAD` and `.git/packed-refs` reader.
/// Works in `<100µs` on both normal repositories (`.git/` directory) and Git worktrees
/// (`.git` file pointing to `gitdir: ...`) without spawning a `git` subprocess.
pub fn read_git_head_fast(repo_dir: &Path) -> Result<GitHeadInfo> {
    let dot_git = repo_dir.join(".git");
    if !dot_git.exists() {
        bail!("{} does not contain .git", repo_dir.display());
    }

    let (git_dir, common_dir, is_worktree) = if dot_git.is_dir() {
        (dot_git.clone(), dot_git, false)
    } else {
        let raw = std::fs::read_to_string(&dot_git)
            .with_context(|| format!("failed reading {}", dot_git.display()))?;
        let gitdir_rel = raw
            .lines()
            .find_map(|line| line.trim().strip_prefix("gitdir:"))
            .map(str::trim)
            .context("malformed .git file: missing gitdir:")?;
        let git_dir = if Path::new(gitdir_rel).is_absolute() {
            PathBuf::from(gitdir_rel)
        } else {
            repo_dir.join(gitdir_rel)
        };
        let commondir_file = git_dir.join("commondir");
        let common_dir = if commondir_file.exists() {
            let rel = std::fs::read_to_string(&commondir_file)
                .unwrap_or_default()
                .trim()
                .to_string();
            if rel.is_empty() {
                git_dir.clone()
            } else {
                git_dir.join(rel)
            }
        } else {
            git_dir.clone()
        };
        (git_dir, common_dir, true)
    };

    let head_raw = std::fs::read_to_string(git_dir.join("HEAD"))
        .with_context(|| format!("failed reading HEAD in {}", git_dir.display()))?;
    let head = head_raw.trim();

    if let Some(ref_name) = head.strip_prefix("ref:").map(str::trim) {
        let branch = ref_name
            .strip_prefix("refs/heads/")
            .unwrap_or(ref_name)
            .to_string();
        let commit_sha = resolve_git_ref(&git_dir, &common_dir, ref_name);
        Ok(GitHeadInfo {
            branch: Some(branch),
            commit_sha,
            is_worktree,
        })
    } else {
        Ok(GitHeadInfo {
            branch: None,
            commit_sha: (!head.is_empty()).then(|| head.to_string()),
            is_worktree,
        })
    }
}

fn resolve_git_ref(git_dir: &Path, common_dir: &Path, ref_name: &str) -> Option<String> {
    for base in [git_dir, common_dir] {
        let loose = base.join(ref_name);
        if let Ok(contents) = std::fs::read_to_string(loose) {
            let trimmed = contents.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    let packed = common_dir.join("packed-refs");
    if let Ok(contents) = std::fs::read_to_string(packed) {
        for line in contents.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('^') {
                continue;
            }
            if let Some((sha, name)) = line.split_once(' ') {
                if name.trim() == ref_name {
                    return Some(sha.trim().to_string());
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct WorktreeSpec {
    pub repo_path: PathBuf,
    pub worktree_path: PathBuf,
    pub branch: String,
    pub base_ref: String,
    /// `"branch_off"` creates `-b <branch> <base_ref>`; `"checkout"` checks out `base_ref` directly.
    pub ref_mode: String,
    /// Optional GitHub PR number (`--mode checkout-pr`): fetched directly via `origin pull/<n>/head`.
    pub pr_number: Option<u32>,
}

/// Attempts an instant zero-copy CoW clone of a directory (`node_modules`, `.venv`, etc.)
/// using APFS `clonefile` (`cp -cR`) on macOS or Btrfs/XFS reflink (`cp --reflink=auto -a`) on Linux.
pub async fn try_cow_clone_dir(src: &Path, dst: &Path) -> bool {
    if !src.is_dir() || dst.exists() {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("cp")
            .args(["-cR"])
            .arg(src)
            .arg(dst)
            .status()
            .await
            .is_ok_and(|s| s.success())
    }
    #[cfg(target_os = "linux")]
    {
        Command::new("cp")
            .args(["--reflink=auto", "-a"])
            .arg(src)
            .arg(dst)
            .status()
            .await
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (src, dst);
        false
    }
}

/// Resolves a shared `CARGO_TARGET_DIR` for sibling Rust worktrees so agents skip cold rebuilds.
pub fn resolve_shared_cargo_target_dir(repo_path: &Path) -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("CARGO_TARGET_DIR")
        && !explicit.trim().is_empty()
    {
        return Some(PathBuf::from(explicit.trim()));
    }
    if repo_path.join("Cargo.toml").exists() {
        return Some(repo_path.join("target"));
    }
    None
}

/// Creates a Git worktree cleanly without mutating the primary checkout, accelerating startup
/// with CoW APFS/Btrfs cloning for local dependency caches (`node_modules`, `.venv`) when present.
pub async fn create_worktree(spec: &WorktreeSpec) -> Result<PathBuf> {
    if let Some(parent) = spec.worktree_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    if let Some(pr_num) = spec.pr_number.filter(|&n| n > 0) {
        // Pure-Git PR checkout (works even when `gh` CLI is absent or unauthenticated!)
        let fetch_out = Command::new("git")
            .arg("-C")
            .arg(&spec.repo_path)
            .args(["fetch", "origin", &format!("pull/{pr_num}/head")])
            .output()
            .await
            .context("failed to fetch PR ref from origin")?;
        if !fetch_out.status.success() {
            let stderr = String::from_utf8_lossy(&fetch_out.stderr);
            bail!(
                "git fetch origin pull/{pr_num}/head failed: {}",
                stderr.trim()
            );
        }
        let target_branch = if !spec.branch.trim().is_empty() {
            spec.branch.trim().to_string()
        } else {
            format!("pr/{pr_num}")
        };
        let add_out = Command::new("git")
            .arg("-C")
            .arg(&spec.repo_path)
            .args(["worktree", "add", "-B", &target_branch])
            .arg(&spec.worktree_path)
            .arg("FETCH_HEAD")
            .output()
            .await
            .context("failed to execute git worktree add for PR")?;
        if !add_out.status.success() {
            // Fallback to detached worktree if `target_branch` is already checked out elsewhere
            let detach_out = Command::new("git")
                .arg("-C")
                .arg(&spec.repo_path)
                .args(["worktree", "add", "--detach"])
                .arg(&spec.worktree_path)
                .arg("FETCH_HEAD")
                .output()
                .await
                .context("failed to execute detached git worktree add for PR")?;
            if !detach_out.status.success() {
                let stderr = String::from_utf8_lossy(&detach_out.stderr);
                bail!("git worktree add (PR #{pr_num}) failed: {}", stderr.trim());
            }
        }
    } else if spec.ref_mode == "checkout" {
        // If `base_ref` is a remote-tracking ref (e.g. `origin/release/v1.1`), create a local
        // tracking branch instead of leaving the user on a detached HEAD.
        let remote_ref_full = format!("refs/remotes/{}", spec.base_ref);
        let is_remote_ref = Command::new("git")
            .arg("-C")
            .arg(&spec.repo_path)
            .args(["show-ref", "--verify", "--quiet", &remote_ref_full])
            .status()
            .await
            .is_ok_and(|s| s.success());

        if is_remote_ref && let Some((_, local_short)) = spec.base_ref.split_once('/') {
            let local_ref_full = format!("refs/heads/{local_short}");
            let local_exists = Command::new("git")
                .arg("-C")
                .arg(&spec.repo_path)
                .args(["show-ref", "--verify", "--quiet", &local_ref_full])
                .status()
                .await
                .is_ok_and(|s| s.success());

            let primary_out = if !local_exists {
                Command::new("git")
                    .arg("-C")
                    .arg(&spec.repo_path)
                    .args(["worktree", "add", "--track", "-b", local_short])
                    .arg(&spec.worktree_path)
                    .arg(&spec.base_ref)
                    .output()
                    .await
                    .context("failed to execute git worktree add --track")?
            } else {
                Command::new("git")
                    .arg("-C")
                    .arg(&spec.repo_path)
                    .args(["worktree", "add"])
                    .arg(&spec.worktree_path)
                    .arg(local_short)
                    .output()
                    .await
                    .context("failed to execute git worktree add for existing local branch")?
            };
            if !primary_out.status.success() {
                // Fallback to detached worktree when the local tracking branch is already checked out elsewhere
                let detach_out = Command::new("git")
                    .arg("-C")
                    .arg(&spec.repo_path)
                    .args(["worktree", "add", "--detach"])
                    .arg(&spec.worktree_path)
                    .arg(&spec.base_ref)
                    .output()
                    .await
                    .context("failed to execute detached git worktree add")?;
                if !detach_out.status.success() {
                    let stderr = String::from_utf8_lossy(&detach_out.stderr);
                    bail!("git worktree add failed: {}", stderr.trim());
                }
            }
        } else {
            let output = Command::new("git")
                .arg("-C")
                .arg(&spec.repo_path)
                .arg("worktree")
                .arg("add")
                .arg(&spec.worktree_path)
                .arg(&spec.base_ref)
                .output()
                .await
                .context("failed to execute git worktree add")?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                bail!("git worktree add failed: {}", stderr.trim());
            }
        }
    } else {
        let output = Command::new("git")
            .arg("-C")
            .arg(&spec.repo_path)
            .args(["worktree", "add", "-b", &spec.branch])
            .arg(&spec.worktree_path)
            .arg(&spec.base_ref)
            .output()
            .await
            .context("failed to execute git worktree add")?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("git worktree add failed: {}", stderr.trim());
        }
    }

    // CoW-clone heavy untracked dependency caches (`node_modules`, `.venv`) without touching Git index
    for dep_dir in ["node_modules", ".venv"] {
        let src = spec.repo_path.join(dep_dir);
        let dst = spec.worktree_path.join(dep_dir);
        if src.is_dir() && !dst.exists() {
            let _ = try_cow_clone_dir(&src, &dst).await;
        }
    }

    Ok(spec.worktree_path.clone())
}

/// Removes a Git worktree and prunes stale worktree admin metadata.
pub async fn remove_worktree(repo_path: &Path, worktree_path: &Path, force: bool) -> Result<()> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo_path).arg("worktree").arg("remove");
    if force {
        cmd.arg("--force");
    }
    cmd.arg(worktree_path);

    let output = cmd
        .output()
        .await
        .context("failed to execute git worktree remove")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git worktree remove failed: {}", stderr.trim());
    }
    Ok(())
}

/// Computes `git diff HEAD` inside a worktree and parses it into structured `PilotDiffFileDto` items.
pub async fn collect_worktree_diff(worktree_path: &Path) -> Result<Vec<PilotDiffFileDto>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(worktree_path)
        .args(["diff", "--unified=3", "HEAD"])
        .output()
        .await
        .context("failed to run git diff")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git diff failed: {}", stderr.trim());
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    Ok(parse_unified_diff(&raw))
}

/// Lists local and remote branches for a Git repository.
pub async fn list_branches(repo_path: &Path) -> Result<Vec<String>> {
    let refs = list_project_refs(repo_path, "").await?;
    Ok(refs.branches)
}

/// Parses `gh pr list --json number,title,headRefName,baseRefName,author,isDraft,updatedAt`.
pub fn parse_gh_pr_list_json(raw: &str) -> Vec<PilotPrRefDto> {
    let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let Some(num) = item.get("number").and_then(|v| v.as_u64()) else {
            continue;
        };
        if num == 0 {
            continue;
        }
        let title = item
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let branch = item
            .get("headRefName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let base_branch = item
            .get("baseRefName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let author = item
            .get("author")
            .and_then(|a| a.get("login"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let is_draft = item
            .get("isDraft")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let updated_at = item
            .get("updatedAt")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        out.push(PilotPrRefDto {
            number: num as u32,
            branch: if branch.is_empty() {
                format!("pr/{num}")
            } else {
                branch
            },
            title,
            base_branch,
            author,
            is_draft,
            updated_at,
        });
    }
    out
}

async fn detect_default_branch(repo_path: &Path, fallback: &str) -> String {
    if let Ok(out) = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .output()
        .await
        && out.status.success()
    {
        let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if let Some(stripped) = raw.strip_prefix("origin/")
            && !stripped.is_empty()
        {
            return stripped.to_string();
        }
    }
    if let Ok(head) = read_git_head_fast(repo_path)
        && let Some(br) = head.branch
        && !br.is_empty()
    {
        return br;
    }
    if !fallback.trim().is_empty() {
        fallback.trim().to_string()
    } else {
        "main".to_string()
    }
}

async fn list_open_prs_via_gh(repo_path: &Path) -> (bool, Vec<PilotPrRefDto>) {
    let mut cmd = Command::new("gh");
    cmd.kill_on_drop(true).current_dir(repo_path).args([
        "pr",
        "list",
        "--state",
        "open",
        "--limit",
        "25",
        "--json",
        "number,title,headRefName,baseRefName,author,isDraft,updatedAt",
    ]);
    match tokio::time::timeout(Duration::from_millis(2200), cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => {
            let raw = String::from_utf8_lossy(&out.stdout);
            (true, parse_gh_pr_list_json(&raw))
        }
        _ => (false, Vec::new()),
    }
}

/// Discovers rich Git branches (with short SHA, remote/local grouping, and live worktree
/// occupancy) concurrently with open GitHub Pull Requests (`gh pr list`) for `RefPicker`.
pub async fn list_project_refs(
    repo_path: &Path,
    default_branch_hint: &str,
) -> Result<PilotProjectRefsResponse> {
    if !repo_path.is_dir() {
        return Ok(PilotProjectRefsResponse {
            default_branch: default_branch_hint.to_string(),
            branches: Vec::new(),
            branch_details: Vec::new(),
            prs: Vec::new(),
            gh_available: false,
        });
    }

    let (default_branch, for_each_out, wt_out, (gh_available, prs)) = tokio::join!(
        detect_default_branch(repo_path, default_branch_hint),
        Command::new("git")
            .arg("-C")
            .arg(repo_path)
            .args([
                "for-each-ref",
                "--format=%(refname:short)\t%(objectname:short=7)\t%(refname)\t%(committerdate:relative)",
                "--sort=-committerdate",
                "refs/heads",
                "refs/remotes",
            ])
            .output(),
        Command::new("git")
            .arg("-C")
            .arg(repo_path)
            .args(["worktree", "list", "--porcelain"])
            .output(),
        list_open_prs_via_gh(repo_path),
    );

    // Map branch name -> (display_path, canonical_path) for every currently checked-out worktree
    let mut occupied_by_branch: HashMap<String, (String, String)> = HashMap::new();
    if let Ok(out) = wt_out
        && out.status.success()
    {
        let raw = String::from_utf8_lossy(&out.stdout);
        for wt in parse_worktree_list_porcelain(&raw, None) {
            if !wt.prunable && !wt.branch.is_empty() && wt.branch != "detached" {
                occupied_by_branch.insert(wt.branch, (wt.display_path, wt.path));
            }
        }
    }

    let mut details: Vec<PilotBranchRefDto> = Vec::new();
    let mut branches: Vec<String> = Vec::new();
    let remote_default = format!("origin/{default_branch}");

    if let Ok(out) = for_each_out
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let mut parts = line.split('\t');
            let name = parts.next().unwrap_or("").trim();
            let sha = parts.next().unwrap_or("").trim();
            let full_ref = parts.next().unwrap_or("").trim();
            let rel_time = parts.next().unwrap_or("").trim();

            if name.is_empty()
                || name.ends_with("/HEAD")
                || name == "origin"
                || details.iter().any(|d| d.name == name)
            {
                continue;
            }
            let is_remote = full_ref.starts_with("refs/remotes/");
            let is_default = name == default_branch || name == remote_default;
            let (checked_out_worktree, checked_out_path) = if !is_remote {
                occupied_by_branch
                    .get(name)
                    .map(|(disp, full)| (Some(disp.clone()), Some(full.clone())))
                    .unwrap_or((None, None))
            } else {
                (None, None)
            };
            details.push(PilotBranchRefDto {
                name: name.to_string(),
                is_remote,
                is_default,
                head_sha: sha.to_string(),
                updated_at: rel_time.to_string(),
                checked_out_worktree,
                checked_out_path,
            });
            if details.len() >= 100 {
                break;
            }
        }
    }

    // Order recommended remote-first default -> local default -> recent local -> recent remote
    details.sort_by_key(|d| {
        if d.is_default && d.is_remote {
            0
        } else if d.is_default && !d.is_remote {
            1
        } else if !d.is_remote {
            2
        } else {
            3
        }
    });
    for d in &details {
        branches.push(d.name.clone());
    }

    Ok(PilotProjectRefsResponse {
        default_branch,
        branches,
        branch_details: details,
        prs,
        gh_available,
    })
}

fn classify_worktree_source(path: &Path, is_main: bool, worktree_root: Option<&Path>) -> String {
    if is_main {
        return "main".to_string();
    }
    if let Some(root) = worktree_root
        && path.starts_with(root)
    {
        return "managed".to_string();
    }
    let normalized = path.to_string_lossy().replace('\\', "/");
    if normalized.contains("/.oarchat/worktrees/") || normalized.ends_with("/.oarchat/worktrees") {
        "managed".to_string()
    } else if normalized.contains("/.paseo/worktrees/") || normalized.ends_with("/.paseo/worktrees")
    {
        "paseo".to_string()
    } else {
        "external".to_string()
    }
}

/// Parses `git worktree list --porcelain` output into structured `PilotWorktreeEntryDto` entries.
pub fn parse_worktree_list_porcelain(
    raw: &str,
    worktree_root: Option<&Path>,
) -> Vec<PilotWorktreeEntryDto> {
    let mut entries = Vec::new();
    let mut cur_path: Option<String> = None;
    let mut cur_sha = String::new();
    let mut cur_branch = String::new();
    let mut cur_detached = false;
    let mut cur_bare = false;
    let mut cur_locked = false;
    let mut cur_prunable = false;

    let flush = |entries: &mut Vec<PilotWorktreeEntryDto>,
                 path: Option<String>,
                 sha: &mut String,
                 branch: &mut String,
                 detached: &mut bool,
                 bare: &mut bool,
                 locked: &mut bool,
                 prunable: &mut bool| {
        if let Some(p) = path
            && !*bare
        {
            let is_main = entries.is_empty();
            let pb = PathBuf::from(&p);
            let branch_val = if !branch.is_empty() {
                branch.clone()
            } else if *detached {
                "detached".to_string()
            } else {
                String::new()
            };
            let short_sha = if sha.chars().all(|c| c == '0') {
                String::new()
            } else {
                sha.chars().take(7).collect()
            };
            entries.push(PilotWorktreeEntryDto {
                display_path: format_tilde_path(&pb),
                source: classify_worktree_source(&pb, is_main, worktree_root),
                path: p,
                branch: branch_val,
                head_sha: short_sha,
                is_main,
                is_dirty: false,
                dirty_count: 0,
                locked: *locked,
                prunable: *prunable,
                active_workspaces: 0,
            });
        }
        sha.clear();
        branch.clear();
        *detached = false;
        *bare = false;
        *locked = false;
        *prunable = false;
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(
                &mut entries,
                cur_path.take(),
                &mut cur_sha,
                &mut cur_branch,
                &mut cur_detached,
                &mut cur_bare,
                &mut cur_locked,
                &mut cur_prunable,
            );
            continue;
        }
        if let Some(p) = trimmed.strip_prefix("worktree ") {
            if cur_path.is_some() {
                flush(
                    &mut entries,
                    cur_path.take(),
                    &mut cur_sha,
                    &mut cur_branch,
                    &mut cur_detached,
                    &mut cur_bare,
                    &mut cur_locked,
                    &mut cur_prunable,
                );
            }
            cur_path = Some(p.trim().to_string());
        } else if let Some(sha) = trimmed.strip_prefix("HEAD ") {
            cur_sha = sha.trim().to_string();
        } else if let Some(ref_name) = trimmed.strip_prefix("branch ") {
            cur_branch = ref_name
                .trim()
                .strip_prefix("refs/heads/")
                .unwrap_or(ref_name.trim())
                .to_string();
        } else if trimmed == "detached" {
            cur_detached = true;
        } else if trimmed == "bare" {
            cur_bare = true;
        } else if trimmed == "locked" || trimmed.starts_with("locked ") {
            cur_locked = true;
        } else if trimmed == "prunable" || trimmed.starts_with("prunable ") {
            cur_prunable = true;
        }
    }

    if cur_path.is_some() {
        flush(
            &mut entries,
            cur_path.take(),
            &mut cur_sha,
            &mut cur_branch,
            &mut cur_detached,
            &mut cur_bare,
            &mut cur_locked,
            &mut cur_prunable,
        );
    }

    entries
}

/// Discovers all real Git worktrees attached to `repo_path` via `git worktree list --porcelain`
/// and enriches each existing directory concurrently with its uncommitted `dirty_count`.
/// Returns `is_git_repo: false` cleanly when `repo_path` is missing or not a Git repository.
pub async fn list_worktrees(
    repo_path: &Path,
    worktree_root: Option<&Path>,
) -> Result<PilotProjectWorktreesResponse> {
    let display_repo = format_tilde_path(repo_path);
    if !repo_path.is_dir() {
        return Ok(PilotProjectWorktreesResponse {
            is_git_repo: false,
            repo_path: display_repo,
            worktrees: Vec::new(),
        });
    }

    let check = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .await;
    let is_git = matches!(
        check,
        Ok(out) if out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "true"
    );
    if !is_git {
        return Ok(PilotProjectWorktreesResponse {
            is_git_repo: false,
            repo_path: display_repo,
            worktrees: Vec::new(),
        });
    }

    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["worktree", "list", "--porcelain"])
        .output()
        .await
        .context("failed to execute git worktree list --porcelain")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git worktree list failed: {}", stderr.trim());
    }

    let raw = String::from_utf8_lossy(&output.stdout);
    let mut entries = parse_worktree_list_porcelain(&raw, worktree_root);
    entries.truncate(32);

    // Concurrently probe dirty file counts across all valid worktree directories (`~15ms` total).
    let mut join_set = tokio::task::JoinSet::new();
    for (idx, ent) in entries.iter().enumerate() {
        if ent.prunable || !Path::new(&ent.path).is_dir() {
            continue;
        }
        let wt_pb = PathBuf::from(&ent.path);
        join_set.spawn(async move {
            let out = Command::new("git")
                .arg("-C")
                .arg(&wt_pb)
                .args(["status", "--porcelain", "--untracked-files=normal"])
                .output()
                .await
                .ok();
            let count = out
                .filter(|o| o.status.success())
                .map(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .lines()
                        .filter(|l| !l.trim().is_empty())
                        .count() as u32
                })
                .unwrap_or(0);
            (idx, count)
        });
    }
    while let Some(res) = join_set.join_next().await {
        if let Ok((idx, count)) = res
            && let Some(ent) = entries.get_mut(idx)
        {
            ent.dirty_count = count;
            ent.is_dirty = count > 0;
        }
    }

    // Filter out missing/prunable ghost directories so users only pick valid disk paths.
    entries.retain(|e| !e.prunable && Path::new(&e.path).is_dir());

    Ok(PilotProjectWorktreesResponse {
        is_git_repo: true,
        repo_path: display_repo,
        worktrees: entries,
    })
}

/// Lists tracked & modified files inside a worktree (capped for fast sidebar/panel rendering).
pub async fn list_workspace_files(worktree_path: &Path) -> Result<Vec<PilotFileEntryDto>> {
    let status_out = Command::new("git")
        .arg("-C")
        .arg(worktree_path)
        .args(["status", "--porcelain"])
        .output()
        .await
        .ok();
    let mut status_map: HashMap<String, String> = HashMap::new();
    if let Some(out) = status_out
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if line.len() >= 4 {
                let code = line[..2].trim().to_string();
                let path = line[3..].trim().to_string();
                if !path.is_empty() {
                    status_map.insert(
                        path,
                        if code.is_empty() {
                            "M".to_string()
                        } else {
                            code
                        },
                    );
                }
            }
        }
    }

    let ls_out = Command::new("git")
        .arg("-C")
        .arg(worktree_path)
        .args(["ls-files", "--cached", "--others", "--exclude-standard"])
        .output()
        .await
        .context("failed to list git files")?;
    if !ls_out.status.success() {
        let stderr = String::from_utf8_lossy(&ls_out.stderr);
        bail!("git ls-files failed: {}", stderr.trim());
    }

    let mut entries = Vec::new();
    for line in String::from_utf8_lossy(&ls_out.stdout).lines().take(400) {
        let rel = line.trim();
        if rel.is_empty() {
            continue;
        }
        let size_bytes = std::fs::metadata(worktree_path.join(rel))
            .ok()
            .map(|m| m.len());
        entries.push(PilotFileEntryDto {
            path: rel.to_string(),
            is_dir: false,
            size_bytes,
            git_status: status_map.get(rel).cloned(),
        });
    }
    Ok(entries)
}

/// Parses standard `git diff --unified=3` output into structured per-file diffs with
/// accurate old/new line numbers for inline review and `+` line-anchored Steer.
pub fn parse_unified_diff(raw: &str) -> Vec<PilotDiffFileDto> {
    let mut files: Vec<PilotDiffFileDto> = Vec::new();
    let mut current: Option<PilotDiffFileDto> = None;
    let mut old_line: u32 = 0;
    let mut new_line: u32 = 0;

    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(done) = current.take() {
                files.push(done);
            }
            let path = rest
                .split_whitespace()
                .nth(1)
                .map(|p| p.trim_start_matches("b/").to_string())
                .unwrap_or_else(|| "unknown".to_string());
            current = Some(PilotDiffFileDto {
                path,
                status: "modified".to_string(),
                additions: 0,
                deletions: 0,
                lines: Vec::new(),
            });
            continue;
        }

        let Some(file) = current.as_mut() else {
            continue;
        };

        if line.starts_with("new file mode ") {
            file.status = "added".to_string();
        } else if line.starts_with("deleted file mode ") {
            file.status = "deleted".to_string();
        } else if line.starts_with("rename to ") {
            file.status = "renamed".to_string();
            file.path = line.trim_start_matches("rename to ").to_string();
        } else if line.starts_with("+++ b/") {
            file.path = line.trim_start_matches("+++ b/").to_string();
        } else if line.starts_with("--- ") || line.starts_with("+++ ") || line.starts_with("index ")
        {
            continue;
        } else if line.starts_with("@@ ") {
            if let Some((o, n)) = parse_hunk_header(line) {
                old_line = o;
                new_line = n;
            }
            file.lines.push(PilotDiffLineDto {
                kind: "hunk".to_string(),
                old_line: None,
                new_line: None,
                text: line.to_string(),
            });
        } else if let Some(added) = line.strip_prefix('+') {
            file.additions += 1;
            file.lines.push(PilotDiffLineDto {
                kind: "add".to_string(),
                old_line: None,
                new_line: Some(new_line),
                text: added.to_string(),
            });
            new_line += 1;
        } else if let Some(deleted) = line.strip_prefix('-') {
            file.deletions += 1;
            file.lines.push(PilotDiffLineDto {
                kind: "del".to_string(),
                old_line: Some(old_line),
                new_line: None,
                text: deleted.to_string(),
            });
            old_line += 1;
        } else if let Some(ctx) = line.strip_prefix(' ') {
            file.lines.push(PilotDiffLineDto {
                kind: "ctx".to_string(),
                old_line: Some(old_line),
                new_line: Some(new_line),
                text: ctx.to_string(),
            });
            old_line += 1;
            new_line += 1;
        }
    }

    if let Some(done) = current.take() {
        files.push(done);
    }

    files
}

fn parse_hunk_header(line: &str) -> Option<(u32, u32)> {
    // Format: @@ -old_start[,old_count] +new_start[,new_count] @@
    let inner = line.strip_prefix("@@ ")?.split(" @@").next()?;
    let mut parts = inner.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let old_start = old_part.split(',').next()?.parse::<u32>().ok()?;
    let new_start = new_part.split(',').next()?.parse::<u32>().ok()?;
    Some((old_start, new_start))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command as StdCommand;

    #[test]
    fn parses_unified_diff_with_line_numbers_and_counts() {
        let sample = "\
diff --git a/src/ws.rs b/src/ws.rs
index 1111111..2222222 100644
--- a/src/ws.rs
+++ b/src/ws.rs
@@ -10,4 +10,5 @@ impl WsClient {
     pub fn connect(&mut self) {
-        self.retries = 0;
+        self.epoch += 1;
+        self.retries = 0;
     }
";
        let files = parse_unified_diff(sample);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "src/ws.rs");
        assert_eq!(files[0].status, "modified");
        assert_eq!(files[0].additions, 2);
        assert_eq!(files[0].deletions, 1);
        assert_eq!(files[0].lines[2].kind, "del");
        assert_eq!(files[0].lines[2].old_line, Some(11));
        assert_eq!(files[0].lines[3].kind, "add");
        assert_eq!(files[0].lines[3].new_line, Some(11));
        assert_eq!(files[0].lines[4].new_line, Some(12));
    }

    #[tokio::test]
    async fn zero_spawn_head_reader_and_worktree_lifecycle_work_on_real_git_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();

        let run = |args: &[&str]| {
            let status = StdCommand::new("git")
                .current_dir(&repo)
                .args(args)
                .env("GIT_AUTHOR_NAME", "OarChat Test")
                .env("GIT_AUTHOR_EMAIL", "test@oarchat.local")
                .env("GIT_COMMITTER_NAME", "OarChat Test")
                .env("GIT_COMMITTER_EMAIL", "test@oarchat.local")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };

        run(&["init", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "hello\n").unwrap();
        run(&["add", "README.md"]);
        run(&["commit", "-m", "init"]);

        let head = read_git_head_fast(&repo).unwrap();
        assert_eq!(head.branch.as_deref(), Some("main"));
        assert!(!head.is_worktree);
        assert!(head.commit_sha.as_ref().is_some_and(|s| s.len() == 40));

        let wt_dir = tmp.path().join("wt-feat");
        create_worktree(&WorktreeSpec {
            repo_path: repo.clone(),
            worktree_path: wt_dir.clone(),
            branch: "feat/pilot-test".to_string(),
            base_ref: "main".to_string(),
            ref_mode: "branch_off".to_string(),
            pr_number: None,
        })
        .await
        .unwrap();

        let wt_head = read_git_head_fast(&wt_dir).unwrap();
        assert_eq!(wt_head.branch.as_deref(), Some("feat/pilot-test"));
        assert!(wt_head.is_worktree);
        assert_eq!(wt_head.commit_sha, head.commit_sha);

        std::fs::write(wt_dir.join("README.md"), "hello\nworld\n").unwrap();
        let diffs = collect_worktree_diff(&wt_dir).await.unwrap();
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].additions, 1);

        remove_worktree(&repo, &wt_dir, true).await.unwrap();
        assert!(!wt_dir.exists());

        // Verify CoW clone & shared CARGO_TARGET_DIR resolution
        std::fs::write(repo.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        assert_eq!(
            resolve_shared_cargo_target_dir(&repo),
            Some(repo.join("target"))
        );
        let src_nm = tmp.path().join("src_nm");
        let dst_nm = tmp.path().join("dst_nm");
        std::fs::create_dir_all(&src_nm).unwrap();
        std::fs::write(src_nm.join("pkg.json"), "{}").unwrap();
        assert!(try_cow_clone_dir(&src_nm, &dst_nm).await);
        assert!(dst_nm.join("pkg.json").exists());
    }

    #[tokio::test]
    async fn lists_real_git_worktrees_with_dirty_counts_and_handles_non_git_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let non_git = tmp.path().join("notes-raw");
        std::fs::create_dir_all(&non_git).unwrap();
        let non_git_resp = list_worktrees(&non_git, None).await.unwrap();
        assert!(!non_git_resp.is_git_repo);
        assert!(non_git_resp.worktrees.is_empty());

        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| {
            let status = StdCommand::new("git")
                .current_dir(&repo)
                .args(args)
                .env("GIT_AUTHOR_NAME", "OarChat Test")
                .env("GIT_AUTHOR_EMAIL", "test@oarchat.local")
                .env("GIT_COMMITTER_NAME", "OarChat Test")
                .env("GIT_COMMITTER_EMAIL", "test@oarchat.local")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run(&["init", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "v1\n").unwrap();
        run(&["add", "README.md"]);
        run(&["commit", "-m", "init"]);

        // 0 extra worktrees (matches `bj` scenario)
        let main_only = list_worktrees(&repo, None).await.unwrap();
        assert!(main_only.is_git_repo);
        assert_eq!(main_only.worktrees.len(), 1);
        assert!(main_only.worktrees[0].is_main);
        assert_eq!(main_only.worktrees[0].branch, "main");
        assert_eq!(main_only.worktrees[0].source, "main");
        assert!(!main_only.worktrees[0].is_dirty);

        // Add an external linked worktree + dirty modification
        let wt_ext = tmp.path().join("ext-worktree");
        create_worktree(&WorktreeSpec {
            repo_path: repo.clone(),
            worktree_path: wt_ext.clone(),
            branch: "feat/existing-wt".to_string(),
            base_ref: "main".to_string(),
            ref_mode: "branch_off".to_string(),
            pr_number: None,
        })
        .await
        .unwrap();
        std::fs::write(wt_ext.join("README.md"), "v2\n").unwrap();
        std::fs::write(wt_ext.join("extra.txt"), "untracked\n").unwrap();

        let listed = list_worktrees(&repo, Some(&tmp.path().join("managed-root")))
            .await
            .unwrap();
        assert!(listed.is_git_repo);
        assert_eq!(listed.worktrees.len(), 2);
        let ext = listed
            .worktrees
            .iter()
            .find(|w| !w.is_main)
            .expect("linked worktree discovered");
        assert_eq!(ext.branch, "feat/existing-wt");
        assert_eq!(ext.source, "external");
        assert!(ext.is_dirty);
        assert_eq!(ext.dirty_count, 2);
        assert_eq!(ext.head_sha.len(), 7);
    }

    #[test]
    fn porcelain_parser_classifies_paseo_managed_locked_and_detached() {
        let sample = "\
worktree /repos/oarchat
HEAD 1111111222222233333333444444445555555566
branch refs/heads/main

worktree /tmp/.paseo/worktrees/abc/fox
HEAD aaaaaaa222222233333333444444445555555566
branch refs/heads/feat/paseo
locked reason here

worktree /tmp/.oarchat/worktrees/pws-1
HEAD bbbbbbb222222233333333444444445555555566
detached
prunable gitdir file points to non-existent location
";
        let entries = parse_worktree_list_porcelain(sample, None);
        assert_eq!(entries.len(), 3);
        assert!(entries[0].is_main);
        assert_eq!(entries[0].source, "main");
        assert_eq!(entries[0].head_sha, "1111111");

        assert!(!entries[1].is_main);
        assert_eq!(entries[1].source, "paseo");
        assert_eq!(entries[1].branch, "feat/paseo");
        assert!(entries[1].locked);
        assert!(!entries[1].prunable);

        assert_eq!(entries[2].source, "managed");
        assert_eq!(entries[2].branch, "detached");
        assert!(entries[2].prunable);

        // Freshly `git init`'d unborn repository emits all-zero HEAD SHA -> must become empty string
        let unborn = "\
worktree /repos/fresh-init
HEAD 0000000000000000000000000000000000000000
branch refs/heads/main
";
        let unborn_entries = parse_worktree_list_porcelain(unborn, None);
        assert_eq!(unborn_entries.len(), 1);
        assert!(unborn_entries[0].is_main);
        assert_eq!(unborn_entries[0].branch, "main");
        assert_eq!(unborn_entries[0].head_sha, "");
    }

    #[test]
    fn parses_real_gh_pr_list_json_payload() {
        let sample = r#"[
            {
                "number": 27,
                "title": "chore(deps): bump actions",
                "headRefName": "dependabot/actions",
                "baseRefName": "main",
                "author": { "login": "app/dependabot" },
                "isDraft": false,
                "updatedAt": "2026-12-28T04:40:10Z"
            },
            {
                "number": 488,
                "title": "Quiet Precision popover polish",
                "headRefName": "feat/popover",
                "baseRefName": "main",
                "author": { "login": "sumian" },
                "isDraft": true,
                "updatedAt": "2026-12-30T08:00:00Z"
            }
        ]"#;
        let prs = parse_gh_pr_list_json(sample);
        assert_eq!(prs.len(), 2);
        assert_eq!(prs[0].number, 27);
        assert_eq!(prs[0].branch, "dependabot/actions");
        assert_eq!(prs[0].author, "app/dependabot");
        assert!(!prs[0].is_draft);
        assert_eq!(prs[1].number, 488);
        assert!(prs[1].is_draft);
    }

    #[tokio::test]
    async fn lists_rich_branches_with_occupancy_and_checks_out_pr_via_pure_git_fetch() {
        let tmp = tempfile::tempdir().unwrap();
        let origin = tmp.path().join("origin.git");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&origin).unwrap();
        std::fs::create_dir_all(&repo).unwrap();

        let run_in = |dir: &Path, args: &[&str]| {
            let st = StdCommand::new("git")
                .current_dir(dir)
                .args(args)
                .env("GIT_AUTHOR_NAME", "OarChat Test")
                .env("GIT_AUTHOR_EMAIL", "test@oarchat.local")
                .env("GIT_COMMITTER_NAME", "OarChat Test")
                .env("GIT_COMMITTER_EMAIL", "test@oarchat.local")
                .status()
                .unwrap();
            assert!(st.success(), "git {args:?} in {} failed", dir.display());
        };

        run_in(&origin, &["init", "--bare", "-b", "main"]);
        run_in(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "base\n").unwrap();
        run_in(&repo, &["add", "README.md"]);
        run_in(&repo, &["commit", "-m", "init"]);
        run_in(
            &repo,
            &["remote", "add", "origin", &origin.display().to_string()],
        );
        run_in(&repo, &["push", "-u", "origin", "main"]);

        // Create a simulated GitHub PR ref `refs/pull/42/head` on origin
        run_in(&repo, &["checkout", "-b", "feat/pr-42"]);
        std::fs::write(repo.join("pr42.txt"), "pr content\n").unwrap();
        run_in(&repo, &["add", "pr42.txt"]);
        run_in(&repo, &["commit", "-m", "pr 42"]);
        run_in(&repo, &["push", "origin", "HEAD:refs/pull/42/head"]);
        run_in(&repo, &["checkout", "main"]);
        run_in(&repo, &["branch", "-D", "feat/pr-42"]);

        // 1. Rich branch list detects `main` occupied in primary worktree
        let refs = list_project_refs(&repo, "main").await.unwrap();
        assert_eq!(refs.default_branch, "main");
        let main_br = refs
            .branch_details
            .iter()
            .find(|b| b.name == "main")
            .expect("local main branch discovered");
        assert!(main_br.is_default);
        assert!(main_br.checked_out_worktree.is_some());
        assert_eq!(main_br.head_sha.len(), 7);

        // 2. Pure-Git PR checkout works without `gh` CLI by fetching `origin pull/42/head`!
        let pr_wt = tmp.path().join("wt-pr-42");
        let created = create_worktree(&WorktreeSpec {
            repo_path: repo.clone(),
            worktree_path: pr_wt.clone(),
            branch: "pr/42".to_string(),
            base_ref: "main".to_string(),
            ref_mode: "checkout".to_string(),
            pr_number: Some(42),
        })
        .await
        .unwrap();
        assert!(created.join("pr42.txt").exists());
        let head = read_git_head_fast(&created).unwrap();
        assert_eq!(head.branch.as_deref(), Some("pr/42"));

        // 3. Checking out a remote-only branch (`origin/release/v1.1`) creates a real local
        // tracking branch `release/v1.1` instead of leaving the user in detached HEAD!
        run_in(&repo, &["checkout", "-b", "release/v1.1"]);
        std::fs::write(repo.join("rel.txt"), "v1.1\n").unwrap();
        run_in(&repo, &["add", "rel.txt"]);
        run_in(&repo, &["commit", "-m", "release v1.1"]);
        run_in(&repo, &["push", "origin", "release/v1.1"]);
        run_in(&repo, &["checkout", "main"]);
        run_in(&repo, &["branch", "-D", "release/v1.1"]);

        let remote_wt = tmp.path().join("wt-remote-release");
        let created_rel = create_worktree(&WorktreeSpec {
            repo_path: repo.clone(),
            worktree_path: remote_wt.clone(),
            branch: "release/v1.1".to_string(),
            base_ref: "origin/release/v1.1".to_string(),
            ref_mode: "checkout".to_string(),
            pr_number: None,
        })
        .await
        .unwrap();
        assert!(created_rel.join("rel.txt").exists());
        let rel_head = read_git_head_fast(&created_rel).unwrap();
        assert_eq!(rel_head.branch.as_deref(), Some("release/v1.1"));
    }
}
