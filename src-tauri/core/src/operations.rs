use anyhow::{bail, Context, Result};
use git2::{BranchType, Repository, RepositoryState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::process::{Command, Stdio};
use std::sync::Mutex;

// Serialize writes, including requests from multiple application windows.
pub(crate) static WRITES: Mutex<()> = Mutex::new(());

/// Non-interactive git command with stall timeouts, for background network work.
fn background_git(root: &std::path::Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(root)
        .args([
            "-c",
            "credential.interactive=false",
            "-c",
            "http.lowSpeedLimit=1",
            "-c",
            "http.lowSpeedTime=30",
        ])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .env("GIT_EDITOR", "true")
        .stdin(Stdio::null());
    if std::env::var_os("GIT_SSH_COMMAND").is_none() && std::env::var_os("GIT_SSH").is_none() {
        command.env("GIT_SSH_COMMAND", "ssh -oBatchMode=yes -oConnectTimeout=10");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}

/// A non-interactive refresh used when opening a project.
pub fn auto_fetch(path: &str) -> Result<()> {
    let _total = crate::perf::Span::new("fetch.total");
    let lock_timer = crate::perf::Span::new("fetch.lock_wait");
    let _guard = WRITES
        .lock()
        .map_err(|_| anyhow::anyhow!("Git 操作鎖定失敗。"))?;
    drop(lock_timer);
    let repo = Repository::open(path).context("無法開啟 Git 儲存庫。")?;
    let root = repo.workdir().context("裸儲存庫不支援自動 Fetch。")?;
    if repo.remotes()?.is_empty() {
        return Ok(());
    }
    let status = background_git(root, &["fetch", "--all", "--no-auto-maintenance"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("無法啟動 Git。")?;
    if !status.success() {
        bail!("請檢查網路與遠端認證，或手動執行 Fetch 查看錯誤。");
    }
    Ok(())
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SyncStatus {
    /// Current branch was fast-forwarded.
    Updated,
    /// Fetched; current branch already contains its upstream.
    UpToDate,
    /// Fetched, but fast-forward is not possible or not safe.
    FetchedOnly,
    /// Nothing to sync (no remotes, bare repository).
    Skipped,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SyncOutcome {
    pub status: SyncStatus,
    pub branch: Option<String>,
    pub message: String,
}

fn last_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or("")
        .to_owned()
}

/// Fetch all remotes, then fast-forward the current branch when it is safe to do so.
pub fn sync_project(path: &str) -> Result<SyncOutcome> {
    let _guard = WRITES
        .lock()
        .map_err(|_| anyhow::anyhow!("Git 操作鎖定失敗。"))?;
    let repo = Repository::open(path).context("無法開啟 Git 儲存庫。")?;
    let outcome = |status, branch: Option<&str>, message: String| SyncOutcome {
        status,
        branch: branch.map(str::to_owned),
        message,
    };
    let Some(root) = repo.workdir() else {
        return Ok(outcome(
            SyncStatus::Skipped,
            None,
            "裸儲存庫不支援同步。".into(),
        ));
    };
    if repo.remotes()?.is_empty() {
        return Ok(outcome(SyncStatus::Skipped, None, "尚未設定遠端。".into()));
    }
    let fetched = background_git(root, &["fetch", "--all", "--no-auto-maintenance"])
        .stdout(Stdio::null())
        .output()
        .context("無法啟動 Git。")?;
    if !fetched.status.success() {
        let detail = last_line(&fetched.stderr);
        bail!(
            "Fetch 失敗{}",
            if detail.is_empty() {
                "，請檢查網路與遠端認證。".to_owned()
            } else {
                format!("：{detail}")
            }
        );
    }
    let fetched_only = |branch: Option<&str>, reason: &str| {
        Ok(outcome(
            SyncStatus::FetchedOnly,
            branch,
            format!("已 Fetch，{reason}"),
        ))
    };
    let Ok(head) = repo.head() else {
        return fetched_only(None, "尚無 commit。");
    };
    if !head.is_branch() {
        return fetched_only(None, "目前不在本機分支上。");
    }
    let name = head.shorthand().context("無法讀取目前分支。")?.to_owned();
    let branch = Some(name.as_str());
    let local = head.target().context("無法讀取目前分支。")?;
    let Ok(upstream) = repo
        .find_branch(&name, BranchType::Local)
        .and_then(|b| b.upstream())
    else {
        return fetched_only(branch, "此分支尚未設定上游。");
    };
    let upstream_name = upstream.name().ok().flatten().unwrap_or("上游").to_owned();
    let remote = upstream.get().target().context("無法讀取上游分支。")?;
    if local == remote {
        return Ok(outcome(SyncStatus::UpToDate, branch, "已是最新。".into()));
    }
    let (ahead, behind) = repo.graph_ahead_behind(local, remote)?;
    if behind == 0 {
        return Ok(outcome(
            SyncStatus::UpToDate,
            branch,
            format!("本機領先 {upstream_name} {ahead} 個 commit。"),
        ));
    }
    if ahead > 0 {
        return fetched_only(
            branch,
            &format!("本機與 {upstream_name} 已分歧（領先 {ahead}、落後 {behind}），請手動處理。"),
        );
    }
    if repo.state() != RepositoryState::Clean {
        return fetched_only(
            branch,
            &format!("有進行中的 Git 操作，落後 {behind} 個 commit。"),
        );
    }
    // Use git itself so user config (autocrlf, LFS filters) is honored.
    let status = background_git(root, &["status", "--porcelain", "--untracked-files=no"])
        .output()
        .context("無法啟動 Git。")?;
    if !status.status.success() {
        return fetched_only(
            branch,
            &format!("無法讀取工作區狀態：{}", last_line(&status.stderr)),
        );
    }
    if !String::from_utf8_lossy(&status.stdout).trim().is_empty() {
        return fetched_only(branch, &format!("工作區有變更，落後 {behind} 個 commit。"));
    }
    // Untracked files that would be overwritten make git refuse the merge safely.
    let merged = background_git(
        root,
        &["merge", "--ff-only", "--no-edit", &remote.to_string()],
    )
    .stdout(Stdio::null())
    .output()
    .context("無法啟動 Git。")?;
    if !merged.status.success() {
        let detail = last_line(&merged.stderr);
        return fetched_only(branch, &format!("快轉失敗：{detail}"));
    }
    let current = Repository::open(path)?.head()?.target();
    if current != Some(remote) {
        return fetched_only(branch, "快轉後 HEAD 與上游不一致，請手動確認。");
    }
    Ok(outcome(
        SyncStatus::Updated,
        branch,
        format!("已快轉 {behind} 個 commit。"),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitOperation {
    Stage,
    Unstage,
    DiscardAll,
    Commit,
    CreateBranch,
    SwitchBranch,
    DeleteBranch,
    SyncBranch,
    Fetch,
    Pull,
    Push,
    AddTag,
    DeleteTag,
    PushTag,
    DeleteRemoteTag,
    Checkout,
    CherryPick,
    Revert,
    Merge,
    Rebase,
    Reset,
    ContinueOperation,
    AbortOperation,
    StashPush,
    StashApply,
    StashPop,
    StashDrop,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GitRequest {
    pub operation: GitOperation,
    #[serde(default)]
    pub files: Vec<String>,
    pub message: Option<String>,
    pub branch: Option<String>,
    pub remote_branch: Option<String>,
    pub oid: Option<String>,
    pub tag: Option<String>,
    pub remote: Option<String>,
    pub expected_remote_oid: Option<String>,
    pub mode: Option<String>,
    pub checkout: Option<bool>,
    pub mainline: Option<u32>,
    pub expected_head: Option<String>,
    pub expected_branch: Option<String>,
    pub expected_local_oid: Option<String>,
    pub stash_index: Option<usize>,
    pub stash_oid: Option<String>,
    pub include_untracked: Option<bool>,
    pub restore_index: Option<bool>,
    pub delete_remote: Option<bool>,
}

fn run(repo: &Repository, args: &[String]) -> Result<String> {
    let (stdout, stderr) = run_git(repo, args)?;
    Ok(format!("{stdout}{stderr}").trim().to_owned())
}

fn run_git(repo: &Repository, args: &[String]) -> Result<(String, String)> {
    let _timer = crate::perf::Span::new(match args.first().map(String::as_str) {
        Some("switch") => "operation.git_switch",
        Some("merge") => "operation.git_merge",
        _ => "operation.git_command",
    });
    let root = repo
        .workdir()
        .context("此操作需要工作目錄，不支援裸儲存庫。")?;
    let mut command = Command::new("git");
    command
        .current_dir(root)
        .args(["-c", "credential.interactive=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .env("GIT_EDITOR", "true")
        .env("GIT_SEQUENCE_EDITOR", "true")
        .stdin(Stdio::null());
    if std::env::var_os("GIT_SSH_COMMAND").is_none() && std::env::var_os("GIT_SSH").is_none() {
        command.env("GIT_SSH_COMMAND", "ssh -oBatchMode=yes");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let output = command
        .output()
        .context("無法啟動 Git，請先安裝 Git 並加入 PATH。")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        bail!("Git 操作失敗：{}", format!("{stdout}{stderr}").trim());
    }
    Ok((stdout.into_owned(), stderr.into_owned()))
}

fn branch_name(request: &GitRequest) -> Result<&str> {
    let branch = request.branch.as_deref().unwrap_or("");
    if branch.starts_with('-') || !git2::Reference::is_valid_name(&format!("refs/heads/{branch}")) {
        bail!("請輸入有效的分支名稱。");
    }
    Ok(branch)
}

pub(crate) fn operation_state(repo: &Repository) -> &'static str {
    match repo.state() {
        RepositoryState::Clean => "clean",
        RepositoryState::Merge => "merge",
        RepositoryState::CherryPick | RepositoryState::CherryPickSequence => "cherryPick",
        RepositoryState::Revert | RepositoryState::RevertSequence => "revert",
        RepositoryState::Rebase
        | RepositoryState::RebaseInteractive
        | RepositoryState::RebaseMerge => "rebase",
        _ => "unsupported",
    }
}

fn require_clean_state(repo: &Repository) -> Result<()> {
    if repo.state() != RepositoryState::Clean {
        bail!("請先繼續或中止目前的 Git 操作。");
    }
    Ok(())
}

fn require_branch(repo: &Repository) -> Result<()> {
    if !repo
        .head()
        .context("尚無 commit，無法執行此操作。")?
        .is_branch()
    {
        bail!("請先切換至本機分支。");
    }
    Ok(())
}

fn require_clean_worktree(repo: &Repository) -> Result<()> {
    let _timer = crate::perf::Span::new("operation.clean_worktree");
    let mut options = git2::StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true);
    if !repo.statuses(Some(&mut options))?.is_empty() {
        bail!("請先提交或處理工作區變更，再執行此操作。");
    }
    Ok(())
}

fn target_commit(repo: &Repository, request: &GitRequest) -> Result<git2::Oid> {
    let value = request.oid.as_deref().context("請選擇目標 commit。")?;
    if value.len() != 40 {
        bail!("目標必須是完整的 commit hash。");
    }
    let oid = git2::Oid::from_str(value).context("Commit hash 無效。")?;
    repo.find_commit(oid)
        .context("找不到目標 commit，請重新整理。")?;
    Ok(oid)
}

#[derive(Serialize)]
pub struct RemoteTag {
    pub name: String,
    pub oid: String,
}

fn tag_push_url(repo: &Repository, remote: &str) -> Result<String> {
    repo.find_remote(remote)
        .context("找不到此遠端，請重新整理。")?;
    let (stdout, _) = run_git(
        repo,
        &["remote", "get-url", "--push", "--all", "--", remote].map(str::to_owned),
    )?;
    let mut urls = stdout.lines();
    let url = urls
        .next()
        .filter(|url| !url.is_empty())
        .context("遠端沒有推送網址。")?;
    if urls.next().is_some() {
        bail!("此遠端設定了多個推送網址，請選擇只有一個推送網址的遠端。");
    }
    Ok(url.to_owned())
}

fn remote_tags_at_commit(
    repo: &Repository,
    url: &str,
    commit: git2::Oid,
    reference: Option<&str>,
) -> Result<Vec<RemoteTag>> {
    let mut args = ["ls-remote", "--tags", "--", url]
        .map(str::to_owned)
        .to_vec();
    if let Some(reference) = reference {
        args.extend([reference.to_owned(), format!("{reference}^{{}}")]);
    }
    let (stdout, _) = run_git(repo, &args)?;
    let mut refs = BTreeMap::new();
    for (oid, reference) in stdout.lines().filter_map(|line| line.split_once('\t')) {
        if let (Ok(oid), Some(name)) = (
            git2::Oid::from_str(oid),
            reference.strip_prefix("refs/tags/"),
        ) {
            refs.insert(name, oid);
        }
    }
    Ok(refs
        .iter()
        .filter(|(name, oid)| {
            !name.ends_with("^{}")
                && refs.get(format!("{name}^{{}}").as_str()).unwrap_or(oid) == &commit
        })
        .map(|(name, oid)| RemoteTag {
            name: (*name).to_owned(),
            oid: oid.to_string(),
        })
        .collect())
}

pub fn read_remote_tags(path: &str, remote: &str, oid: &str) -> Result<Vec<RemoteTag>> {
    let repo = Repository::open(path).context("無法開啟 Git 儲存庫。")?;
    let commit = git2::Oid::from_str(oid).context("Commit hash 無效。")?;
    repo.find_commit(commit)
        .context("找不到目標 commit，請重新整理。")?;
    let url = tag_push_url(&repo, remote)?;
    remote_tags_at_commit(&repo, &url, commit, None)
}

pub fn git_operation(path: &str, request: GitRequest) -> Result<String> {
    let _total = crate::perf::Span::new("operation.total");
    let lock_timer = crate::perf::Span::new("operation.lock_wait");
    let _guard = WRITES
        .lock()
        .map_err(|_| anyhow::anyhow!("Git 操作鎖定失敗。"))?;
    drop(lock_timer);
    let repo = Repository::open(path).context("無法開啟 Git 儲存庫。")?;
    if repo.is_bare() {
        bail!("此操作需要工作目錄，不支援裸儲存庫。");
    }
    if let Some(expected) = &request.expected_head {
        let current = repo
            .head()
            .ok()
            .and_then(|head| head.target())
            .map(|oid| oid.to_string());
        if current.as_deref() != (!expected.is_empty()).then_some(expected.as_str()) {
            bail!("HEAD 已變更，請重新整理並重新開啟操作對話框。");
        }
    }
    if let Some(expected) = &request.expected_branch {
        let current = repo
            .head()
            .ok()
            .map(|head| head.name().unwrap_or("").to_owned());
        if current.as_ref() != Some(expected) {
            bail!("目前分支已變更，請重新開啟操作對話框。");
        }
    }
    let mut args: Vec<String> = Vec::new();
    match request.operation {
        GitOperation::StashPush => {
            require_clean_state(&repo)?;
            repo.head().context("尚無 commit，無法儲存 Stash。")?;
            if repo.index()?.has_conflicts() {
                bail!("請先解決工作區衝突並暫存檔案，再儲存 Stash。");
            }
            let include_untracked = request.include_untracked.unwrap_or(false);
            let mut options = git2::StatusOptions::new();
            options
                .include_untracked(include_untracked)
                .recurse_untracked_dirs(true);
            let has_changes = repo.statuses(Some(&mut options))?.iter().any(|entry| {
                !entry.status().intersects(git2::Status::IGNORED)
                    && (include_untracked || !entry.status().contains(git2::Status::WT_NEW))
            });
            if !has_changes {
                bail!("沒有可儲存的變更；若只有未追蹤檔案，請勾選包含未追蹤檔案。");
            }
            args.extend(["stash", "push"].map(str::to_owned));
            if include_untracked {
                args.push("--include-untracked".into());
            }
            let message = request.message.as_deref().unwrap_or("").trim();
            if !message.is_empty() {
                args.extend(["--message", message].map(str::to_owned));
            }
        }
        GitOperation::StashApply | GitOperation::StashPop | GitOperation::StashDrop => {
            require_clean_state(&repo)?;
            let target =
                super::stash::target(&repo, request.stash_index, request.stash_oid.as_deref())?;
            let command = match request.operation {
                GitOperation::StashApply => "apply",
                GitOperation::StashPop => "pop",
                _ => "drop",
            };
            if command != "drop" && repo.index()?.has_conflicts() {
                bail!("請先解決工作區衝突並暫存檔案，再套用 Stash。");
            }
            args.extend(["stash", command].map(str::to_owned));
            if command != "drop" && request.restore_index.unwrap_or(false) {
                args.push("--index".into());
            }
            // Apply accepts an immutable object id; pop/drop require a verified stash ref.
            args.push(if command == "apply" {
                request.stash_oid.clone().unwrap()
            } else {
                target
            });
        }
        GitOperation::DiscardAll => {
            require_clean_state(&repo)?;
            if repo.head().is_ok() {
                run(&repo, &["reset".into(), "--hard".into(), "HEAD".into()])?;
            } else {
                run(
                    &repo,
                    &[
                        "rm".into(),
                        "--cached".into(),
                        "-r".into(),
                        "--ignore-unmatch".into(),
                        "--".into(),
                        ".".into(),
                    ],
                )?;
            }
            args.extend(["clean", "-fd"].map(str::to_owned));
        }
        GitOperation::Stage | GitOperation::Unstage => {
            let stage = matches!(request.operation, GitOperation::Stage);
            let mut paths = BTreeSet::new();
            for file in &request.files {
                super::validate_file(file)?;
                if file
                    .split(['/', '\\'])
                    .any(|part| part.eq_ignore_ascii_case(".git"))
                {
                    bail!("不能操作 Git 內部檔案。");
                }
            }
            let mut options = git2::StatusOptions::new();
            options
                .include_untracked(true)
                .recurse_untracked_dirs(true)
                .renames_head_to_index(true)
                .renames_index_to_workdir(true);
            let statuses = repo.statuses(Some(&mut options))?;
            for entry in statuses.iter() {
                let eligible = if stage {
                    git2::Status::WT_NEW
                        | git2::Status::WT_MODIFIED
                        | git2::Status::WT_DELETED
                        | git2::Status::WT_RENAMED
                        | git2::Status::WT_TYPECHANGE
                        | git2::Status::CONFLICTED
                } else {
                    git2::Status::INDEX_NEW
                        | git2::Status::INDEX_MODIFIED
                        | git2::Status::INDEX_DELETED
                        | git2::Status::INDEX_RENAMED
                        | git2::Status::INDEX_TYPECHANGE
                };
                if !entry.status().intersects(eligible) {
                    continue;
                }
                let deltas = [entry.head_to_index(), entry.index_to_workdir()];
                let entry_paths: Vec<_> = deltas
                    .iter()
                    .flatten()
                    .flat_map(|delta| [delta.old_file().path(), delta.new_file().path()])
                    .flatten()
                    .filter_map(|path| path.to_str())
                    .chain(entry.path())
                    .collect();
                if request.files.is_empty()
                    || entry_paths
                        .iter()
                        .any(|p| request.files.iter().any(|f| f == p))
                {
                    let delta = if stage {
                        entry.index_to_workdir()
                    } else {
                        entry.head_to_index()
                    };
                    let affected: Vec<_> = delta
                        .iter()
                        .flat_map(|delta| [delta.old_file().path(), delta.new_file().path()])
                        .flatten()
                        .filter_map(|path| path.to_str())
                        .collect();
                    let affected = if affected.is_empty() {
                        entry.path().into_iter().collect()
                    } else {
                        affected
                    };
                    for file in affected {
                        paths.insert(format!(":(literal){file}"));
                    }
                }
            }
            if paths.is_empty() {
                bail!("沒有可操作的變更檔案，請重新整理。");
            }
            if stage {
                args.extend(["add", "--all", "--"].map(str::to_owned));
            } else if repo.head().is_ok() {
                args.extend(["restore", "--staged", "--"].map(str::to_owned));
            } else {
                args.extend(
                    ["rm", "--cached", "--force", "--ignore-unmatch", "--"].map(str::to_owned),
                );
            }
            args.extend(paths);
        }
        GitOperation::Commit => {
            if repo.state() != RepositoryState::Clean {
                bail!("請先在 Git 中完成目前的合併或變基操作。");
            }
            let message = request.message.as_deref().unwrap_or("").trim();
            if message.is_empty() {
                bail!("請輸入提交訊息。");
            }
            args.extend(["commit", "-m", message].map(str::to_owned));
        }
        GitOperation::CreateBranch | GitOperation::SwitchBranch => {
            if repo.state() != RepositoryState::Clean {
                bail!("請先完成目前的合併或變基操作，再切換分支。");
            }
            let branch = branch_name(&request)?;
            if matches!(request.operation, GitOperation::CreateBranch)
                && request.checkout == Some(false)
            {
                args.extend(["branch", branch].map(str::to_owned));
                if request.oid.is_some() {
                    args.push(target_commit(&repo, &request)?.to_string());
                }
                return run(&repo, &args);
            }
            args.push("switch".into());
            if matches!(request.operation, GitOperation::CreateBranch) {
                args.push("-c".into());
            } else {
                repo.find_branch(branch, BranchType::Local)
                    .context("找不到此本機分支。")?;
            }
            args.push(branch.into());
            if matches!(request.operation, GitOperation::CreateBranch) && request.oid.is_some() {
                args.push(target_commit(&repo, &request)?.to_string());
            }
        }
        GitOperation::DeleteBranch => {
            require_clean_state(&repo)?;
            let name = branch_name(&request)?;
            let local = repo
                .find_branch(name, BranchType::Local)
                .context("找不到此本機分支，請重新整理。")?;
            if local.is_head() {
                bail!("無法刪除目前分支，請先切換分支。");
            }
            let local_oid = local.get().peel_to_commit()?.id().to_string();
            if request.expected_local_oid.as_deref() != Some(local_oid.as_str()) {
                bail!("本機分支已變更，請重新開啟刪除對話框。");
            }
            let remote_oid = if request.delete_remote == Some(true) {
                repo.find_remote("origin").context("找不到 origin 遠端。")?;
                let remote = repo
                    .find_branch(&format!("origin/{name}"), BranchType::Remote)
                    .context("找不到 origin 同名分支，請先 Fetch 並重新整理。")?;
                let oid = remote.get().peel_to_commit()?.id().to_string();
                if request.oid.as_deref() != Some(oid.as_str()) {
                    bail!("origin 分支已變更，請重新開啟刪除對話框。");
                }
                Some(oid)
            } else {
                None
            };
            run(
                &repo,
                &["branch".into(), "-d".into(), "--".into(), name.into()],
            )?;
            if let Some(oid) = remote_oid {
                let reference = format!("refs/heads/{name}");
                return run(
                    &repo,
                    &[
                        "push".into(),
                        format!("--force-with-lease={reference}:{oid}"),
                        "origin".into(),
                        format!(":{reference}"),
                    ],
                )
                .context("本機分支已刪除，但刪除 origin 分支失敗");
            }
            return Ok("本機分支已刪除。".into());
        }
        GitOperation::SyncBranch => {
            require_clean_state(&repo)?;
            let name = branch_name(&request)?;
            let oid = target_commit(&repo, &request)?;
            let remote = request
                .remote_branch
                .as_deref()
                .context("請選擇遠端分支。")?;
            if remote.starts_with('-')
                || !git2::Reference::is_valid_name(&format!("refs/remotes/{remote}"))
            {
                bail!("遠端分支名稱無效。");
            }
            let remote_ref = repo
                .find_branch(remote, BranchType::Remote)
                .context("找不到此遠端分支，請先 Fetch 並重新整理。")?;
            if remote_ref.get().peel_to_commit()?.id() != oid {
                bail!("遠端分支已變更，請重新整理並重新開啟同步對話框。");
            }
            let local = repo
                .find_branch(name, BranchType::Local)
                .context("找不到此本機分支，請先 Checkout 遠端分支以建立本機追蹤分支。")?;
            let old = local.get().peel_to_commit()?.id();
            if request.expected_local_oid.as_deref() != Some(old.to_string().as_str()) {
                bail!("本機分支已變更，請重新開啟同步對話框。");
            }
            if old == oid {
                bail!("本機分支已同步至此遠端紀錄。");
            }
            if !repo.graph_descendant_of(oid, old)? {
                bail!("無法快轉同步：本機分支有獨有提交或歷史已分歧，請先處理合併或 Rebase。");
            }
            if local.is_head() {
                require_clean_worktree(&repo)?;
                args.extend(["merge", "--ff-only", "--no-edit"].map(str::to_owned));
                args.push(oid.to_string());
            } else {
                // Git validates fast-forward updates and refuses branches checked out
                // in another worktree. The pinned SHA avoids following a moving remote ref.
                args.extend(
                    [
                        "fetch",
                        "--no-tags",
                        "--no-prune",
                        "--no-prune-tags",
                        "--no-write-fetch-head",
                        "--no-recurse-submodules",
                        "--no-auto-maintenance",
                        "--no-write-commit-graph",
                        ".",
                    ]
                    .map(str::to_owned),
                );
                args.push(format!("{oid}:refs/heads/{name}"));
            }
        }
        GitOperation::AddTag
        | GitOperation::DeleteTag
        | GitOperation::PushTag
        | GitOperation::DeleteRemoteTag => {
            require_clean_state(&repo)?;
            let oid = target_commit(&repo, &request)?;
            let name = request.tag.as_deref().unwrap_or("");
            let reference_name = format!("refs/tags/{name}");
            if !git2::Reference::is_valid_name(&reference_name)
                || (matches!(request.operation, GitOperation::AddTag) && name.starts_with('-'))
            {
                bail!("請輸入有效的 Tag 名稱。");
            }
            if matches!(request.operation, GitOperation::DeleteRemoteTag) {
                let remote = request.remote.as_deref().context("請選擇遠端儲存庫。")?;
                let expected = request
                    .expected_remote_oid
                    .as_deref()
                    .context("請重新查詢遠端 Tag。")?;
                let url = tag_push_url(&repo, remote)?;
                let tags = remote_tags_at_commit(&repo, &url, oid, Some(&reference_name))?;
                if !tags
                    .iter()
                    .any(|tag| tag.name == name && tag.oid == expected)
                {
                    bail!("遠端 Tag 已變更，請重新選擇。");
                }
                return run(
                    &repo,
                    &[
                        "push".into(),
                        "--no-follow-tags".into(),
                        "--recurse-submodules=no".into(),
                        format!("--force-with-lease={reference_name}:{expected}"),
                        "--".into(),
                        url,
                        format!(":{reference_name}"),
                    ],
                );
            }
            if matches!(
                request.operation,
                GitOperation::DeleteTag | GitOperation::PushTag
            ) {
                let reference = repo
                    .find_reference(&reference_name)
                    .context("找不到此本機 Tag，請重新整理。")?;
                let target = reference.target().context("Tag 不是直接參照，無法刪除。")?;
                if !reference
                    .peel_to_commit()
                    .is_ok_and(|commit| commit.id() == oid)
                {
                    bail!("Tag 指向的 commit 已變更，請重新整理。");
                }
                if matches!(request.operation, GitOperation::PushTag) {
                    let remote = request.remote.as_deref().context("請選擇遠端儲存庫。")?;
                    let url = tag_push_url(&repo, remote)?;
                    return run(
                        &repo,
                        &[
                            "push".into(),
                            "--no-follow-tags".into(),
                            "--recurse-submodules=no".into(),
                            "--".into(),
                            url,
                            format!("{target}:{reference_name}"),
                        ],
                    );
                }
                return run(
                    &repo,
                    &[
                        "update-ref".into(),
                        "--no-deref".into(),
                        "-d".into(),
                        reference_name,
                        target.to_string(),
                    ],
                );
            }
            args.extend(["tag", "--no-sign"].map(str::to_owned));
            if let Some(message) = request.message.as_deref().filter(|m| !m.trim().is_empty()) {
                args.extend(["--annotate", "--message", message].map(str::to_owned));
            }
            args.extend([name.to_owned(), oid.to_string()]);
        }
        GitOperation::Checkout => {
            require_clean_state(&repo)?;
            let oid = target_commit(&repo, &request)?;
            if let Some(remote) = request.remote_branch.as_deref() {
                let branch = branch_name(&request)?;
                if remote.starts_with('-')
                    || !git2::Reference::is_valid_name(&format!("refs/remotes/{remote}"))
                {
                    bail!("遠端分支名稱無效。");
                }
                let reference = repo
                    .find_branch(remote, BranchType::Remote)
                    .context("找不到此遠端分支，請先 Fetch 並重新整理。")?;
                if reference.get().peel_to_commit()?.id() != oid {
                    bail!("此遠端分支已不在目標 commit，請重新整理。");
                }
                if let Ok(local) = repo.find_branch(branch, BranchType::Local) {
                    let old = local.get().peel_to_commit()?.id();
                    if request.expected_local_oid.as_deref() != Some(old.to_string().as_str()) {
                        bail!("本機分支已變更，請重新整理。");
                    }
                    if let Ok(upstream) = local.upstream() {
                        if upstream.name()? != Some(remote) {
                            bail!("同名本機分支追蹤其他遠端分支，請先確認其追蹤設定。");
                        }
                    }
                    if old != oid {
                        let ancestry_timer = crate::perf::Span::new("operation.ancestry");
                        let fast_forward = repo.graph_descendant_of(oid, old)?;
                        drop(ancestry_timer);
                        if !fast_forward {
                            bail!("無法快轉同步：本機分支有獨有提交或歷史已分歧，請先處理合併或 Rebase。");
                        }
                        require_clean_worktree(&repo)?;
                    }
                    if !local.is_head() {
                        run(&repo, &["switch".into(), branch.into()])?;
                    }
                    if old != oid {
                        return run(
                            &repo,
                            &[
                                "merge".into(),
                                "--ff-only".into(),
                                "--no-edit".into(),
                                oid.to_string(),
                            ],
                        );
                    }
                    return Ok("已切換至本機分支。".into());
                }
                if request.expected_local_oid.is_some() {
                    bail!("本機分支已變更，請重新整理。");
                }
                args.extend(["switch", "--create", branch, "--track"].map(str::to_owned));
                args.push(format!("refs/remotes/{remote}"));
            } else if request
                .branch
                .as_deref()
                .is_some_and(|branch| !branch.is_empty())
            {
                let branch = branch_name(&request)?;
                let reference = repo
                    .find_branch(branch, BranchType::Local)
                    .context("找不到此本機分支。")?;
                if reference.get().peel_to_commit()?.id() != oid {
                    bail!("此分支已不在目標 commit，請重新整理。");
                }
                args.extend(["switch", branch].map(str::to_owned));
            } else {
                args.extend(["switch".into(), "--detach".into(), oid.to_string()]);
            }
        }
        GitOperation::CherryPick
        | GitOperation::Revert
        | GitOperation::Merge
        | GitOperation::Rebase
        | GitOperation::Reset => {
            require_clean_state(&repo)?;
            require_branch(&repo)?;
            let oid = target_commit(&repo, &request)?;
            if !matches!(request.operation, GitOperation::Reset) {
                require_clean_worktree(&repo)?;
            }
            match request.operation {
                GitOperation::CherryPick | GitOperation::Revert => {
                    let revert = matches!(request.operation, GitOperation::Revert);
                    args.extend(
                        [if revert { "revert" } else { "cherry-pick" }, "--no-edit"]
                            .map(str::to_owned),
                    );
                    let count = repo.find_commit(oid)?.parent_count();
                    if count > 1 {
                        let parent = request
                            .mainline
                            .context("請選擇 Merge commit 的主線父 commit。")?;
                        if parent == 0 || parent as usize > count {
                            bail!("主線父 commit 無效。");
                        }
                        args.extend(["--mainline".into(), parent.to_string()]);
                    } else if request.mainline.is_some() {
                        bail!("此 commit 不需要主線父 commit。");
                    }
                }
                GitOperation::Merge => {
                    args.extend(["merge", "--no-edit"].map(str::to_owned));
                    match request.mode.as_deref().unwrap_or("auto") {
                        "auto" => args.push("--ff".into()),
                        "noFf" => args.push("--no-ff".into()),
                        "ffOnly" => args.push("--ff-only".into()),
                        _ => bail!("Merge 模式無效。"),
                    }
                }
                GitOperation::Rebase => args.extend(
                    [
                        "-c",
                        "rebase.updateRefs=false",
                        "rebase",
                        "--no-autostash",
                        "--no-rebase-merges",
                    ]
                    .map(str::to_owned),
                ),
                GitOperation::Reset => {
                    args.push("reset".into());
                    args.push(
                        match request.mode.as_deref().unwrap_or("soft") {
                            "soft" => "--soft",
                            "mixed" => "--mixed",
                            "hard" => "--hard",
                            _ => bail!("Reset 模式無效。"),
                        }
                        .into(),
                    );
                }
                _ => unreachable!(),
            }
            args.push(oid.to_string());
        }
        GitOperation::ContinueOperation | GitOperation::AbortOperation => {
            let abort = matches!(request.operation, GitOperation::AbortOperation);
            if !abort && repo.index()?.has_conflicts() {
                bail!("請先解決衝突並暫存檔案，再繼續操作。");
            }
            let state = operation_state(&repo);
            let command = match state {
                "merge" => "merge",
                "cherryPick" => "cherry-pick",
                "revert" => "revert",
                "rebase" => "rebase",
                _ => bail!("目前沒有可繼續或中止的 Git 操作。"),
            };
            if state == "merge" && !abort {
                args.extend(["commit", "--no-edit"].map(str::to_owned));
            } else {
                args.extend(
                    [command, if abort { "--abort" } else { "--continue" }].map(str::to_owned),
                );
            }
        }
        GitOperation::Fetch => {
            if repo.remotes()?.is_empty() {
                bail!("此專案尚未設定遠端。");
            }
            args.extend(["fetch", "--all"].map(str::to_owned));
        }
        GitOperation::Pull => {
            let mut options = git2::StatusOptions::new();
            options.include_untracked(true).recurse_untracked_dirs(true);
            if repo.state() != RepositoryState::Clean
                || !repo.statuses(Some(&mut options))?.is_empty()
            {
                bail!("請先提交或處理工作區變更，再執行 Pull。");
            }
            let head = repo.head().context("尚無 commit，無法 Pull。")?;
            if !head.is_branch() {
                bail!("請先切換至本機分支。");
            }
            let name = head.shorthand().context("無法讀取目前分支。")?;
            repo.find_branch(name, BranchType::Local)?
                .upstream()
                .context("此分支尚未設定上游。")?;
            args.extend(["pull", "--ff-only", "--no-rebase"].map(str::to_owned));
        }
        GitOperation::Push => {
            let head = repo.head().context("尚無 commit，無法 Push。")?;
            if !head.is_branch() {
                bail!("請先切換至本機分支。");
            }
            let name = head.shorthand().context("無法讀取目前分支。")?;
            let config = repo.config()?;
            let remote = config.get_string(&format!("branch.{name}.remote")).ok();
            let target = config.get_string(&format!("branch.{name}.merge")).ok();
            let (remote, target, set_upstream) = match (remote, target) {
                (Some(remote), Some(target)) => (remote, target, false),
                _ => {
                    repo.find_remote("origin")
                        .context("尚未設定上游或 origin 遠端。")?;
                    ("origin".into(), format!("refs/heads/{name}"), true)
                }
            };
            if remote.starts_with('-') || !target.starts_with("refs/heads/") {
                bail!("上游設定無效，請先修正分支遠端設定。");
            }
            args.extend(["push", "--no-follow-tags"].map(str::to_owned));
            if set_upstream {
                args.push("--set-upstream".into());
            }
            args.extend([remote, format!("HEAD:{target}")]);
        }
    }
    run(&repo, &args)
}
