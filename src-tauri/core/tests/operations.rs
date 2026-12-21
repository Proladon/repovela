use git2::Repository;
use repovela_core::{
    git_operation, read_remote_tags, read_repository, sync_project, GitRequest, SyncStatus,
};
use serde_json::json;
use std::path::Path;

fn setup(path: &Path) -> Repository {
    let repo = Repository::init(path).unwrap();
    configure(&repo);
    repo
}

#[test]
fn stash_saves_partial_index_and_untracked_then_applies_and_drops_without_changing_head() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    std::fs::write(dir.path().join(".gitignore"), "ignored.txt\n").unwrap();
    let head = write_save(dir.path(), "file.txt", "base\n", "base");
    std::fs::write(dir.path().join("file.txt"), "staged\n").unwrap();
    run(
        dir.path(),
        json!({"operation":"stage", "files":["file.txt"]}),
    )
    .unwrap();
    std::fs::write(dir.path().join("file.txt"), "unstaged\n").unwrap();
    std::fs::write(dir.path().join("新檔案.txt"), "new\n").unwrap();
    std::fs::write(dir.path().join("ignored.txt"), "keep\n").unwrap();
    run(dir.path(), json!({"operation":"stashPush", "message":"工作 暫存", "includeUntracked":true, "expectedHead":head.to_string()})).unwrap();
    let snapshot = read_repository(dir.path().to_str().unwrap(), true, 500).unwrap();
    assert_eq!(snapshot.stashes.len(), 1);
    assert!(snapshot.stashes[0].message.contains("工作 暫存"));
    assert_eq!(snapshot.stashes[0].index, 0);
    assert!(!snapshot.stashes[0].date.is_empty());
    assert!(snapshot.working_files.is_empty());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
        "base\n"
    );
    assert!(!dir.path().join("新檔案.txt").exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("ignored.txt")).unwrap(),
        "keep\n"
    );
    let oid = &snapshot.stashes[0].oid;
    run(
        dir.path(),
        json!({"operation":"stashApply", "stashIndex":0, "stashOid":oid, "restoreIndex":true}),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
        "unstaged\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("新檔案.txt")).unwrap(),
        "new\n"
    );
    let indexed = repo
        .index()
        .unwrap()
        .get_path(Path::new("file.txt"), 0)
        .unwrap();
    assert_eq!(repo.find_blob(indexed.id).unwrap().content(), b"staged\n");
    assert_eq!(
        read_repository(dir.path().to_str().unwrap(), true, 500)
            .unwrap()
            .stashes
            .len(),
        1
    );
    let index_before = std::fs::read(repo.path().join("index")).unwrap();
    run(
        dir.path(),
        json!({"operation":"stashDrop", "stashIndex":0, "stashOid":oid}),
    )
    .unwrap();
    assert!(read_repository(dir.path().to_str().unwrap(), true, 500)
        .unwrap()
        .stashes
        .is_empty());
    assert_eq!(
        std::fs::read(repo.path().join("index")).unwrap(),
        index_before
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
        "unstaged\n"
    );
    assert_eq!(repo.head().unwrap().target(), Some(head));
}

#[test]
fn stash_default_leaves_untracked_and_pop_removes_only_after_success() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    write_save(dir.path(), "file.txt", "base\n", "base");
    std::fs::write(dir.path().join("file.txt"), "saved\n").unwrap();
    std::fs::write(dir.path().join("untracked.txt"), "new\n").unwrap();
    run(dir.path(), json!({"operation":"stashPush"})).unwrap();
    assert!(dir.path().join("untracked.txt").exists());
    let snapshot = read_repository(dir.path().to_str().unwrap(), false, 500).unwrap();
    assert_eq!(snapshot.stashes.len(), 1);
    run(dir.path(), json!({"operation":"stashPop", "stashIndex":0, "stashOid":snapshot.stashes[0].oid, "restoreIndex":false})).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
        "saved\n"
    );
    assert!(read_repository(dir.path().to_str().unwrap(), true, 500)
        .unwrap()
        .stashes
        .is_empty());
    let indexed = repo
        .index()
        .unwrap()
        .get_path(Path::new("file.txt"), 0)
        .unwrap();
    assert_eq!(repo.find_blob(indexed.id).unwrap().content(), b"base\n");
}

#[test]
fn stash_rejects_stale_indices_invalid_targets_and_overwrite_of_dirty_files() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    write_save(dir.path(), "file.txt", "base\n", "base");
    std::fs::write(dir.path().join("file.txt"), "first\n").unwrap();
    run(
        dir.path(),
        json!({"operation":"stashPush", "message":"first"}),
    )
    .unwrap();
    let first = read_repository(dir.path().to_str().unwrap(), true, 500)
        .unwrap()
        .stashes
        .remove(0);
    std::fs::write(dir.path().join("file.txt"), "second\n").unwrap();
    run(
        dir.path(),
        json!({"operation":"stashPush", "message":"second"}),
    )
    .unwrap();
    let before_index = std::fs::read(repo.path().join("index")).unwrap();
    for operation in ["stashApply", "stashPop", "stashDrop"] {
        let error = run(
            dir.path(),
            json!({"operation":operation, "stashIndex":0, "stashOid":first.oid}),
        )
        .unwrap_err();
        assert!(error.to_string().contains("清單已變更"));
        assert!(run(
            dir.path(),
            json!({"operation":operation, "stashIndex":0, "stashOid":"--all"})
        )
        .is_err());
        assert!(run(dir.path(), json!({"operation":operation})).is_err());
    }
    assert_eq!(
        std::fs::read(repo.path().join("index")).unwrap(),
        before_index
    );
    let snapshot = read_repository(dir.path().to_str().unwrap(), true, 500).unwrap();
    assert_eq!(snapshot.stashes.len(), 2);
    assert_eq!(snapshot.stashes[1].oid, first.oid);
    std::fs::write(dir.path().join("file.txt"), "do not overwrite\n").unwrap();
    assert!(run(
        dir.path(),
        json!({"operation":"stashPop", "stashIndex":0, "stashOid":snapshot.stashes[0].oid})
    )
    .is_err());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
        "do not overwrite\n"
    );
    assert_eq!(
        read_repository(dir.path().to_str().unwrap(), true, 500)
            .unwrap()
            .stashes
            .len(),
        2
    );
}

#[test]
fn stash_pop_conflict_keeps_stash_and_conflict_contents() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    write_save(dir.path(), "file.txt", "base\n", "base");
    std::fs::write(dir.path().join("file.txt"), "saved\n").unwrap();
    run(dir.path(), json!({"operation":"stashPush"})).unwrap();
    let oid = read_repository(dir.path().to_str().unwrap(), true, 500)
        .unwrap()
        .stashes[0]
        .oid
        .clone();
    write_save(dir.path(), "file.txt", "advanced\n", "advance");
    assert!(run(
        dir.path(),
        json!({"operation":"stashPop", "stashIndex":0, "stashOid":oid, "restoreIndex":false})
    )
    .is_err());
    assert!(repo.index().unwrap().has_conflicts());
    let conflict = std::fs::read_to_string(dir.path().join("file.txt")).unwrap();
    assert!(conflict.contains("saved") && conflict.contains("advanced"));
    let snapshot = read_repository(dir.path().to_str().unwrap(), true, 500).unwrap();
    assert_eq!(snapshot.stashes.len(), 1);
    assert_eq!(snapshot.stashes[0].oid, oid);
    assert!(run(dir.path(), json!({"operation":"stashPush"})).is_err());
    assert!(run(
        dir.path(),
        json!({"operation":"stashApply", "stashIndex":0, "stashOid":oid})
    )
    .is_err());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
        conflict
    );
}

#[test]
fn stash_requires_a_commit_and_changes_and_can_save_only_untracked() {
    let dir = tempfile::tempdir().unwrap();
    setup(dir.path());
    std::fs::write(dir.path().join("file.txt"), "base\n").unwrap();
    assert!(run(
        dir.path(),
        json!({"operation":"stashPush", "includeUntracked":true})
    )
    .is_err());
    save(dir.path(), "base");
    assert!(run(dir.path(), json!({"operation":"stashPush"})).is_err());
    std::fs::write(dir.path().join("new.txt"), "new\n").unwrap();
    assert!(run(dir.path(), json!({"operation":"stashPush"})).is_err());
    assert!(dir.path().join("new.txt").exists());
    run(
        dir.path(),
        json!({"operation":"stashPush", "includeUntracked":true}),
    )
    .unwrap();
    assert!(!dir.path().join("new.txt").exists());
    assert_eq!(
        read_repository(dir.path().to_str().unwrap(), true, 500)
            .unwrap()
            .stashes
            .len(),
        1
    );
}

fn configure(repo: &Repository) {
    let mut config = repo.config().unwrap();
    config.set_str("user.name", "測試作者").unwrap();
    config.set_str("user.email", "test@example.com").unwrap();
    config.set_bool("commit.gpgsign", false).unwrap();
    config.set_bool("core.autocrlf", false).unwrap();
    config
        .set_str("core.hooksPath", "unused-test-hooks")
        .unwrap();
}

fn run(path: &Path, value: serde_json::Value) -> anyhow::Result<String> {
    let request: GitRequest = serde_json::from_value(value).unwrap();
    git_operation(path.to_str().unwrap(), request)
}

fn save(path: &Path, message: &str) {
    run(path, json!({"operation": "stage"})).unwrap();
    run(path, json!({"operation": "commit", "message": message})).unwrap();
}

fn index(repo: &Repository) -> git2::Index {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    index
}

fn head(path: &Path) -> git2::Oid {
    Repository::open(path)
        .unwrap()
        .head()
        .unwrap()
        .target()
        .unwrap()
}
fn write_save(path: &Path, file: &str, content: &str, message: &str) -> git2::Oid {
    std::fs::write(path.join(file), content).unwrap();
    save(path, message);
    head(path)
}

#[test]
fn sync_other_branch_fast_forwards_without_checkout_or_worktree_changes() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    let base = write_save(dir.path(), "file.txt", "base\n", "base");
    let latest = write_save(dir.path(), "file.txt", "latest\n", "latest");
    let original = repo.head().unwrap().name().unwrap().to_owned();
    repo.branch("同步/中文", &repo.find_commit(base).unwrap(), false)
        .unwrap();
    repo.remote("origin", "unused-offline-remote").unwrap();
    repo.reference("refs/remotes/origin/main", latest, true, "fixture")
        .unwrap();
    repo.find_branch("同步/中文", git2::BranchType::Local)
        .unwrap()
        .set_upstream(Some("origin/main"))
        .unwrap();
    let snapshot = read_repository(dir.path().to_str().unwrap(), true, 500).unwrap();
    assert_eq!(
        snapshot
            .branches
            .iter()
            .find(|b| b.name == "同步/中文")
            .unwrap()
            .upstream
            .as_deref(),
        Some("origin/main")
    );
    std::fs::write(dir.path().join("file.txt"), "dirty\n").unwrap();
    let before_index = std::fs::read(repo.path().join("index")).unwrap();
    let before_config = std::fs::read(repo.path().join("config")).unwrap();
    let before_fetch_head = std::fs::read(repo.path().join("FETCH_HEAD")).ok();
    run(dir.path(), json!({"operation":"syncBranch", "branch":"同步/中文", "remoteBranch":"origin/main", "oid":latest.to_string(), "expectedLocalOid":base.to_string(), "expectedHead":latest.to_string(), "expectedBranch":original})).unwrap();
    assert_eq!(
        repo.find_branch("同步/中文", git2::BranchType::Local)
            .unwrap()
            .get()
            .target(),
        Some(latest)
    );
    assert_eq!(repo.head().unwrap().name(), Some(original.as_str()));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
        "dirty\n"
    );
    assert_eq!(
        std::fs::read(repo.path().join("index")).unwrap(),
        before_index
    );
    assert_eq!(
        std::fs::read(repo.path().join("config")).unwrap(),
        before_config
    );
    assert_eq!(
        std::fs::read(repo.path().join("FETCH_HEAD")).ok(),
        before_fetch_head
    );
    assert_eq!(
        repo.find_reference("refs/remotes/origin/main")
            .unwrap()
            .target(),
        Some(latest)
    );
}

#[test]
fn sync_current_branch_requires_clean_worktree_and_updates_files() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    let base = write_save(dir.path(), "file.txt", "base\n", "base");
    let latest = write_save(dir.path(), "file.txt", "latest\n", "latest");
    repo.remote("origin", "unused-offline-remote").unwrap();
    repo.reference("refs/remotes/origin/main", latest, true, "fixture")
        .unwrap();
    run(
        dir.path(),
        json!({"operation":"createBranch", "branch":"old", "oid":base.to_string()}),
    )
    .unwrap();
    let request = json!({"operation":"syncBranch", "branch":"old", "remoteBranch":"origin/main", "oid":latest.to_string(), "expectedLocalOid":base.to_string(), "expectedHead":base.to_string(), "expectedBranch":"refs/heads/old"});
    for staged in [false, true] {
        std::fs::write(dir.path().join("file.txt"), "dirty\n").unwrap();
        if staged {
            run(dir.path(), json!({"operation":"stage"})).unwrap();
        }
        let before_index = std::fs::read(repo.path().join("index")).unwrap();
        assert!(run(dir.path(), request.clone()).is_err());
        assert_eq!(head(dir.path()), base);
        assert_eq!(
            std::fs::read(repo.path().join("index")).unwrap(),
            before_index
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
            "dirty\n"
        );
        run(
            dir.path(),
            json!({"operation":"reset", "oid":base.to_string(), "mode":"hard"}),
        )
        .unwrap();
    }
    run(dir.path(), request).unwrap();
    assert_eq!(head(dir.path()), latest);
    assert_eq!(repo.head().unwrap().shorthand(), Some("old"));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
        "latest\n"
    );
    assert!(repo.statuses(None).unwrap().is_empty());
}

#[test]
fn sync_refuses_stale_invalid_divergent_and_ahead_branches() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    let base = write_save(dir.path(), "file.txt", "base\n", "base");
    let latest = write_save(dir.path(), "file.txt", "latest\n", "latest");
    repo.branch("old", &repo.find_commit(base).unwrap(), false)
        .unwrap();
    repo.remote("origin", "unused-offline-remote").unwrap();
    repo.reference("refs/remotes/origin/main", latest, true, "fixture")
        .unwrap();
    let valid = json!({"operation":"syncBranch", "branch":"old", "remoteBranch":"origin/main", "oid":latest.to_string(), "expectedLocalOid":base.to_string()});
    for (key, value) in [
        ("branch", "--bad".to_owned()),
        ("branch", "missing".to_owned()),
        ("remoteBranch", "--bad".to_owned()),
        ("remoteBranch", "origin/missing".to_owned()),
        ("oid", base.to_string()),
        ("expectedLocalOid", latest.to_string()),
        ("expectedLocalOid", String::new()),
        ("expectedHead", base.to_string()),
        ("expectedBranch", "refs/heads/old".to_owned()),
    ] {
        let mut request = valid.clone();
        request[key] = json!(value);
        assert!(run(dir.path(), request).is_err());
        assert_eq!(
            repo.find_branch("old", git2::BranchType::Local)
                .unwrap()
                .get()
                .target(),
            Some(base)
        );
    }
    run(
        dir.path(),
        json!({"operation":"switchBranch", "branch":"old"}),
    )
    .unwrap();
    let fork = write_save(dir.path(), "file.txt", "fork\n", "fork");
    let divergent = json!({"operation":"syncBranch", "branch":"old", "remoteBranch":"origin/main", "oid":latest.to_string(), "expectedLocalOid":fork.to_string()});
    assert!(run(dir.path(), divergent)
        .unwrap_err()
        .to_string()
        .contains("分歧"));
    repo.reference("refs/remotes/origin/main", base, true, "fixture")
        .unwrap();
    assert!(run(dir.path(), json!({"operation":"syncBranch", "branch":"old", "remoteBranch":"origin/main", "oid":base.to_string(), "expectedLocalOid":fork.to_string()})).is_err());
    repo.reference("refs/remotes/origin/main", fork, true, "fixture")
        .unwrap();
    assert!(run(dir.path(), json!({"operation":"syncBranch", "branch":"old", "remoteBranch":"origin/main", "oid":fork.to_string(), "expectedLocalOid":fork.to_string()})).is_err());
    assert_eq!(head(dir.path()), fork);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
        "fork\n"
    );
}

#[test]
fn sync_refuses_branches_checked_out_in_other_worktrees() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    let base = write_save(dir.path(), "file.txt", "base\n", "base");
    let latest = write_save(dir.path(), "file.txt", "latest\n", "latest");
    repo.remote("origin", "unused-offline-remote").unwrap();
    repo.reference("refs/remotes/origin/main", latest, true, "fixture")
        .unwrap();
    let local = repo
        .branch("old", &repo.find_commit(base).unwrap(), false)
        .unwrap();
    let worktree_dir = tempfile::tempdir().unwrap();
    let worktree_path = worktree_dir.path().join("linked");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(local.get()));
    let worktree = repo
        .worktree("linked", &worktree_path, Some(&options))
        .unwrap();
    let result = run(
        dir.path(),
        json!({"operation":"syncBranch", "branch":"old", "remoteBranch":"origin/main", "oid":latest.to_string(), "expectedLocalOid":base.to_string()}),
    );
    assert!(result.is_err());
    assert_eq!(
        repo.find_branch("old", git2::BranchType::Local)
            .unwrap()
            .get()
            .target(),
        Some(base)
    );
    assert_eq!(head(&worktree_path), base);
    assert_eq!(
        std::fs::read_to_string(worktree_path.join("file.txt")).unwrap(),
        "base\n"
    );
    drop(worktree);
}

#[test]
fn tags_branches_and_checkout_use_selected_commit_and_validate_stale_requests() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    let base = write_save(dir.path(), "file.txt", "base\n", "base");
    let branch = repo.head().unwrap().shorthand().unwrap().to_owned();
    let latest = write_save(dir.path(), "file.txt", "latest\n", "latest");
    run(
        dir.path(),
        json!({"operation": "addTag", "tag": "v1", "oid": base.to_string()}),
    )
    .unwrap();
    run(dir.path(), json!({"operation": "addTag", "tag": "release/中文", "oid": base.to_string(), "message": "註解"})).unwrap();
    assert_eq!(
        repo.find_reference("refs/tags/v1")
            .unwrap()
            .peel_to_commit()
            .unwrap()
            .id(),
        base
    );
    assert_eq!(
        repo.find_reference("refs/tags/release/中文")
            .unwrap()
            .peel_to_tag()
            .unwrap()
            .message(),
        Some("註解\n")
    );
    run(dir.path(), json!({"operation": "createBranch", "branch": "from-base", "oid": base.to_string(), "checkout": false})).unwrap();
    assert_eq!(head(dir.path()), latest);
    assert_eq!(
        repo.find_reference("refs/heads/from-base")
            .unwrap()
            .target(),
        Some(base)
    );
    for invalid in ["--force", "bad name", "../bad"] {
        assert!(run(
            dir.path(),
            json!({"operation": "addTag", "tag": invalid, "oid": base.to_string()})
        )
        .is_err());
    }
    assert!(run(
        dir.path(),
        json!({"operation": "checkout", "branch": branch, "oid": base.to_string()})
    )
    .is_err());
    assert!(run(
        dir.path(),
        json!({"operation": "reset", "oid": base.to_string(), "expectedHead": base.to_string()})
    )
    .is_err());
    assert!(run(dir.path(), json!({"operation": "reset", "oid": base.to_string(), "expectedHead": latest.to_string(), "expectedBranch": "refs/heads/from-base"})).is_err());
    assert_eq!(head(dir.path()), latest);
    run(
        dir.path(),
        json!({"operation": "checkout", "oid": base.to_string()}),
    )
    .unwrap();
    assert!(repo.head_detached().unwrap());
    assert_eq!(head(dir.path()), base);
    run(
        dir.path(),
        json!({"operation": "checkout", "oid": latest.to_string(), "branch": branch}),
    )
    .unwrap();
    assert!(!repo.head_detached().unwrap());
    assert_eq!(head(dir.path()), latest);
    assert!(run(
        dir.path(),
        json!({"operation": "addTag", "tag": "no", "oid": "HEAD"})
    )
    .is_err());
}

#[test]
fn delete_tag_removes_only_the_selected_ref_and_rejects_a_moved_tag() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    let base = write_save(dir.path(), "file.txt", "base\n", "base");
    let latest = write_save(dir.path(), "file.txt", "latest\n", "latest");
    let target = repo.find_object(base, None).unwrap();
    repo.tag_lightweight("v1", &target, false).unwrap();
    repo.tag(
        "release/中文",
        &target,
        &repo.signature().unwrap(),
        "註解",
        false,
    )
    .unwrap();
    let delete = |tag: &str| {
        run(
            dir.path(),
            json!({"operation": "deleteTag", "tag": tag, "oid": base.to_string()}),
        )
    };

    delete("release/中文").unwrap();
    assert_eq!(
        repo.refname_to_id("refs/tags/release/中文")
            .unwrap_err()
            .code(),
        git2::ErrorCode::NotFound
    );
    assert_eq!(repo.refname_to_id("refs/tags/v1").unwrap(), base);

    repo.reference("refs/tags/v1", latest, true, "move tag")
        .unwrap();
    assert!(delete("v1").unwrap_err().to_string().contains("已變更"));
    assert_eq!(repo.refname_to_id("refs/tags/v1").unwrap(), latest);

    repo.reference("refs/tags/v1", base, true, "restore tag")
        .unwrap();
    delete("v1").unwrap();
    let snapshot = read_repository(dir.path().to_str().unwrap(), true, 500).unwrap();
    assert!(snapshot.rows.iter().all(|row| row.tags.is_empty()));
    assert_eq!(head(dir.path()), latest);
}

#[test]
fn tag_push_and_remote_delete_use_only_the_selected_tag_on_the_push_remote() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    let fetch_dir = tempfile::tempdir().unwrap();
    let fetch_repo = Repository::init_bare(fetch_dir.path()).unwrap();
    let push_dir = tempfile::tempdir().unwrap();
    let push_repo = Repository::init_bare(push_dir.path()).unwrap();
    repo.remote("origin", fetch_dir.path().to_str().unwrap())
        .unwrap();
    let mut config = repo.config().unwrap();
    config
        .set_str("remote.origin.pushurl", push_dir.path().to_str().unwrap())
        .unwrap();
    config.set_bool("push.followTags", true).unwrap();

    let base = write_save(dir.path(), "file.txt", "base\n", "base");
    let target = repo.find_object(base, None).unwrap();
    repo.tag_lightweight("v1", &target, false).unwrap();
    let name = "release/中文";
    let reference = "refs/tags/release/中文";
    let annotated = repo
        .tag(name, &target, &repo.signature().unwrap(), "註解", false)
        .unwrap();
    let push = |tag: &str| {
        run(
            dir.path(),
            json!({"operation": "pushTag", "tag": tag, "remote": "origin", "oid": base.to_string()}),
        )
    };
    let list =
        || read_remote_tags(dir.path().to_str().unwrap(), "origin", &base.to_string()).unwrap();
    let delete = |expected: git2::Oid| {
        run(
            dir.path(),
            json!({"operation": "deleteRemoteTag", "tag": name, "remote": "origin", "oid": base.to_string(), "expectedRemoteOid": expected.to_string()}),
        )
    };

    push("v1").unwrap();
    assert_eq!(push_repo.refname_to_id("refs/tags/v1").unwrap(), base);
    assert!(push_repo.head().is_err());
    assert!(push_repo.refname_to_id(reference).is_err());
    assert!(fetch_repo.refname_to_id("refs/tags/v1").is_err());

    push(name).unwrap();
    let tags = list();
    assert_eq!(tags.len(), 2);
    assert_eq!(tags[0].name, name);
    assert_eq!(tags[0].oid, annotated.to_string());
    assert_eq!(push_repo.refname_to_id(reference).unwrap(), annotated);

    push_repo
        .reference(reference, base, true, "replace tag object")
        .unwrap();
    assert!(push(name).is_err());
    assert!(delete(annotated)
        .unwrap_err()
        .to_string()
        .contains("已變更"));
    assert_eq!(push_repo.refname_to_id(reference).unwrap(), base);
    push_repo
        .reference(reference, annotated, true, "restore tag object")
        .unwrap();
    delete(annotated).unwrap();
    assert!(push_repo.refname_to_id(reference).is_err());
    assert_eq!(repo.refname_to_id(reference).unwrap(), annotated);

    run(
        dir.path(),
        json!({"operation": "deleteTag", "tag": "v1", "oid": base.to_string()}),
    )
    .unwrap();
    let tags = list();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].name, "v1");
    assert!(repo.refname_to_id("refs/tags/v1").is_err());
}

#[test]
fn remote_checkout_fast_forwards_existing_branch_and_rejects_unsafe_updates() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    let base = write_save(dir.path(), "file.txt", "base\n", "base");
    let latest = write_save(dir.path(), "file.txt", "latest\n", "latest");
    repo.remote("origin", "unused-offline-remote").unwrap();
    repo.reference("refs/remotes/origin/release", latest, true, "fixture")
        .unwrap();
    repo.branch("release", &repo.find_commit(base).unwrap(), false)
        .unwrap();
    let request = json!({"operation":"checkout", "oid":latest.to_string(), "remoteBranch":"origin/release", "branch":"release", "expectedLocalOid":base.to_string()});
    std::fs::write(dir.path().join("file.txt"), "dirty\n").unwrap();
    assert!(run(dir.path(), request.clone()).is_err());
    assert_eq!(head(dir.path()), latest);
    std::fs::write(dir.path().join("file.txt"), "latest\n").unwrap();
    let mut stale = request.clone();
    stale["expectedLocalOid"] = json!(latest.to_string());
    assert!(run(dir.path(), stale).is_err());
    run(dir.path(), request).unwrap();
    assert_eq!(repo.head().unwrap().shorthand(), Some("release"));
    assert_eq!(head(dir.path()), latest);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
        "latest\n"
    );
    repo.reference("refs/remotes/origin/release", base, true, "fixture")
        .unwrap();
    assert!(run(dir.path(), json!({"operation":"checkout", "oid":base.to_string(), "remoteBranch":"origin/release", "branch":"release", "expectedLocalOid":latest.to_string()})).is_err());
    assert_eq!(head(dir.path()), latest);
}

#[test]
fn remote_checkout_creates_tracking_branches_and_merges_latest_into_master() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    let base = write_save(dir.path(), "file.txt", "base\n", "base");
    let latest = write_save(dir.path(), "file.txt", "latest\n", "latest");
    let original = repo.head().unwrap().shorthand().unwrap().to_owned();
    repo.remote("origin", "unused-offline-remote").unwrap();
    repo.reference("refs/remotes/origin/master", base, true, "fixture")
        .unwrap();
    repo.reference("refs/remotes/origin/release/2.102", latest, true, "fixture")
        .unwrap();
    repo.set_head_detached(latest).unwrap();
    repo.find_branch(&original, git2::BranchType::Local)
        .unwrap()
        .delete()
        .unwrap();
    let snapshot = read_repository(dir.path().to_str().unwrap(), true, 500).unwrap();
    assert!(snapshot.branches.iter().all(|b| b.is_remote));
    assert_eq!(
        snapshot
            .branches
            .iter()
            .find(|b| b.name == "origin/release/2.102")
            .unwrap()
            .local_name
            .as_deref(),
        Some("release/2.102")
    );
    assert!(run(
        dir.path(),
        json!({"operation":"merge", "oid":base.to_string()})
    )
    .is_err());
    for remote in ["--bad", "origin/missing", "origin/master"] {
        assert!(run(dir.path(), json!({"operation":"checkout", "oid":latest.to_string(), "remoteBranch":remote, "branch":"release/2.102"})).is_err());
    }
    run(dir.path(), json!({"operation":"checkout", "oid":latest.to_string(), "remoteBranch":"origin/release/2.102", "branch":"release/2.102"})).unwrap();
    assert!(!repo.head_detached().unwrap());
    assert_eq!(repo.head().unwrap().shorthand(), Some("release/2.102"));
    assert_eq!(
        repo.find_branch("release/2.102", git2::BranchType::Local)
            .unwrap()
            .upstream()
            .unwrap()
            .name()
            .unwrap(),
        Some("origin/release/2.102")
    );
    assert!(run(dir.path(), json!({"operation":"checkout", "oid":latest.to_string(), "remoteBranch":"origin/release/2.102", "branch":"release/2.102"})).is_err());
    std::fs::write(dir.path().join("file.txt"), "dirty\n").unwrap();
    assert!(run(dir.path(), json!({"operation":"checkout", "oid":base.to_string(), "remoteBranch":"origin/master", "branch":"master"})).is_err());
    assert!(repo.find_branch("master", git2::BranchType::Local).is_err());
    assert_eq!(head(dir.path()), latest);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
        "dirty\n"
    );
    std::fs::write(dir.path().join("file.txt"), "latest\n").unwrap();
    run(dir.path(), json!({"operation":"checkout", "oid":base.to_string(), "remoteBranch":"origin/master", "branch":"master"})).unwrap();
    run(dir.path(), json!({"operation":"merge", "oid":latest.to_string(), "mode":"auto", "expectedBranch":"refs/heads/master", "expectedHead":base.to_string()})).unwrap();
    assert_eq!(repo.head().unwrap().shorthand(), Some("master"));
    assert_eq!(head(dir.path()), latest);
    assert_eq!(
        repo.find_reference("refs/remotes/origin/master")
            .unwrap()
            .target(),
        Some(base)
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
        "latest\n"
    );
}

#[test]
fn cherry_pick_and_revert_apply_the_target_changes() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    let base = write_save(dir.path(), "base.txt", "base\n", "base");
    let original = repo.head().unwrap().shorthand().unwrap().to_owned();
    run(
        dir.path(),
        json!({"operation": "createBranch", "branch": "feature"}),
    )
    .unwrap();
    let feature = write_save(dir.path(), "feature.txt", "feature\n", "feature");
    run(
        dir.path(),
        json!({"operation": "switchBranch", "branch": original}),
    )
    .unwrap();
    run(
        dir.path(),
        json!({"operation": "cherryPick", "oid": feature.to_string()}),
    )
    .unwrap();
    let picked = repo.find_commit(head(dir.path())).unwrap();
    assert_eq!(picked.parent_id(0).unwrap(), base);
    assert!(dir.path().join("feature.txt").exists());
    run(
        dir.path(),
        json!({"operation": "revert", "oid": picked.id().to_string()}),
    )
    .unwrap();
    assert!(!dir.path().join("feature.txt").exists());
    assert_eq!(
        repo.find_commit(head(dir.path()))
            .unwrap()
            .parent_id(0)
            .unwrap(),
        picked.id()
    );
}

#[test]
fn merge_and_merge_revert_use_the_selected_mainline() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    write_save(dir.path(), "base.txt", "base\n", "base");
    let original = repo.head().unwrap().shorthand().unwrap().to_owned();
    run(
        dir.path(),
        json!({"operation": "createBranch", "branch": "feature"}),
    )
    .unwrap();
    let feature = write_save(dir.path(), "feature.txt", "feature\n", "feature");
    run(
        dir.path(),
        json!({"operation": "switchBranch", "branch": original}),
    )
    .unwrap();
    let before = write_save(dir.path(), "main.txt", "main\n", "main");
    assert!(run(
        dir.path(),
        json!({"operation": "merge", "mode": "ffOnly", "oid": feature.to_string()})
    )
    .is_err());
    assert_eq!(head(dir.path()), before);
    run(
        dir.path(),
        json!({"operation": "merge", "mode": "noFf", "oid": feature.to_string()}),
    )
    .unwrap();
    let merged = head(dir.path());
    assert_eq!(repo.find_commit(merged).unwrap().parent_count(), 2);
    assert!(run(
        dir.path(),
        json!({"operation": "revert", "oid": merged.to_string()})
    )
    .is_err());
    assert!(run(
        dir.path(),
        json!({"operation": "revert", "oid": merged.to_string(), "mainline": 3})
    )
    .is_err());
    run(
        dir.path(),
        json!({"operation": "revert", "oid": merged.to_string(), "mainline": 1}),
    )
    .unwrap();
    assert!(!dir.path().join("feature.txt").exists());
    assert!(dir.path().join("main.txt").exists());
}

#[test]
fn rebase_replays_current_branch_onto_target_commit() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    write_save(dir.path(), "base.txt", "base\n", "base");
    let original = repo.head().unwrap().shorthand().unwrap().to_owned();
    run(
        dir.path(),
        json!({"operation": "createBranch", "branch": "feature"}),
    )
    .unwrap();
    let old = write_save(dir.path(), "feature.txt", "feature\n", "feature");
    run(
        dir.path(),
        json!({"operation": "switchBranch", "branch": original}),
    )
    .unwrap();
    let target = write_save(dir.path(), "main.txt", "main\n", "main");
    run(
        dir.path(),
        json!({"operation": "switchBranch", "branch": "feature"}),
    )
    .unwrap();
    run(
        dir.path(),
        json!({"operation": "rebase", "oid": target.to_string()}),
    )
    .unwrap();
    let rebased = repo.find_commit(head(dir.path())).unwrap();
    assert_ne!(rebased.id(), old);
    assert_eq!(rebased.parent_id(0).unwrap(), target);
    assert!(dir.path().join("main.txt").exists());
    assert!(dir.path().join("feature.txt").exists());
}

#[test]
fn reset_modes_preserve_or_replace_index_and_worktree_as_requested() {
    for mode in ["soft", "mixed", "hard"] {
        let dir = tempfile::tempdir().unwrap();
        let repo = setup(dir.path());
        let base = write_save(dir.path(), "file.txt", "base\n", "base");
        write_save(dir.path(), "file.txt", "committed\n", "latest");
        std::fs::write(dir.path().join("file.txt"), "dirty\n").unwrap();
        run(
            dir.path(),
            json!({"operation": "reset", "mode": mode, "oid": base.to_string()}),
        )
        .unwrap();
        assert_eq!(head(dir.path()), base);
        let indexed = index(&repo).get_path(Path::new("file.txt"), 0).unwrap();
        assert_eq!(
            repo.find_blob(indexed.id).unwrap().content(),
            if mode == "soft" {
                b"committed\n".as_slice()
            } else {
                b"base\n".as_slice()
            }
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
            if mode == "hard" { "base\n" } else { "dirty\n" }
        );
    }
}

#[test]
fn conflicted_operations_can_abort_or_continue_after_staging_resolution() {
    for operation in ["merge", "cherryPick", "rebase", "revert"] {
        for abort in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let repo = setup(dir.path());
            write_save(dir.path(), "file.txt", "base\n", "base");
            let original = repo.head().unwrap().shorthand().unwrap().to_owned();
            run(
                dir.path(),
                json!({"operation": "createBranch", "branch": "feature"}),
            )
            .unwrap();
            let target = write_save(dir.path(), "file.txt", "feature\n", "feature");
            run(
                dir.path(),
                json!({"operation": "switchBranch", "branch": original}),
            )
            .unwrap();
            let before = write_save(dir.path(), "file.txt", "main\n", "main");
            assert!(run(
                dir.path(),
                json!({"operation": operation, "oid": target.to_string()})
            )
            .is_err());
            let snapshot = read_repository(dir.path().to_str().unwrap(), true, 20).unwrap();
            assert_ne!(snapshot.operation_state, "clean");
            assert!(snapshot.working_files.iter().any(|f| f.conflict));
            if abort {
                run(dir.path(), json!({"operation": "abortOperation"})).unwrap();
                assert_eq!(head(dir.path()), before);
                assert_eq!(
                    std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
                    "main\n"
                );
            } else {
                assert!(run(dir.path(), json!({"operation": "continueOperation"})).is_err());
                std::fs::write(dir.path().join("file.txt"), "resolved\n").unwrap();
                run(
                    dir.path(),
                    json!({"operation": "stage", "files": ["file.txt"]}),
                )
                .unwrap();
                run(dir.path(), json!({"operation": "continueOperation"})).unwrap();
                assert_eq!(
                    std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
                    "resolved\n"
                );
            }
            assert_eq!(
                read_repository(dir.path().to_str().unwrap(), true, 20)
                    .unwrap()
                    .operation_state,
                "clean"
            );
        }
    }
}

#[test]
fn unborn_partial_staging_unstages_without_changing_worktree_and_commits_only_index() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    let file = dir.path().join("中文 [a].txt");
    std::fs::write(&file, "staged\n").unwrap();
    run(
        dir.path(),
        json!({"operation": "stage", "files": ["中文 [a].txt"]}),
    )
    .unwrap();
    std::fs::write(&file, "unstaged\n").unwrap();
    run(
        dir.path(),
        json!({"operation": "unstage", "files": ["中文 [a].txt"]}),
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "unstaged\n");
    assert!(index(&repo).is_empty());
    run(dir.path(), json!({"operation": "stage"})).unwrap();
    std::fs::write(&file, "remaining\n").unwrap();
    std::fs::write(dir.path().join("other.txt"), "not committed\n").unwrap();
    run(
        dir.path(),
        json!({"operation": "commit", "message": "初始提交\n\n詳細說明"}),
    )
    .unwrap();
    let tree = repo.head().unwrap().peel_to_tree().unwrap();
    let entry = tree.get_path(Path::new("中文 [a].txt")).unwrap();
    assert_eq!(repo.find_blob(entry.id()).unwrap().content(), b"unstaged\n");
    assert!(tree.get_path(Path::new("other.txt")).is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "remaining\n");
    assert!(run(dir.path(), json!({"operation": "commit", "message": " "})).is_err());
    assert!(run(
        dir.path(),
        json!({"operation": "commit", "message": "empty"})
    )
    .is_err());
}

#[test]
fn stages_deletions_and_unstages_without_restoring_files() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    std::fs::write(dir.path().join("deleted.txt"), "base\n").unwrap();
    save(dir.path(), "base");
    std::fs::remove_file(dir.path().join("deleted.txt")).unwrap();
    run(
        dir.path(),
        json!({"operation": "stage", "files": ["deleted.txt"]}),
    )
    .unwrap();
    assert!(index(&repo).get_path(Path::new("deleted.txt"), 0).is_none());
    run(
        dir.path(),
        json!({"operation": "unstage", "files": ["deleted.txt"]}),
    )
    .unwrap();
    assert!(index(&repo).get_path(Path::new("deleted.txt"), 0).is_some());
    assert!(!dir.path().join("deleted.txt").exists());
}

#[test]
fn unstages_renames_as_a_pair() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    std::fs::write(dir.path().join("before.txt"), "same\n").unwrap();
    save(dir.path(), "base");
    std::fs::rename(dir.path().join("before.txt"), dir.path().join("after.txt")).unwrap();
    run(dir.path(), json!({"operation": "stage"})).unwrap();
    let snapshot = read_repository(dir.path().to_str().unwrap(), true, 10).unwrap();
    run(
        dir.path(),
        json!({"operation": "unstage", "files": [snapshot.working_files[0].path]}),
    )
    .unwrap();
    let index = index(&repo);
    assert!(index.get_path(Path::new("before.txt"), 0).is_some());
    assert!(index.get_path(Path::new("after.txt"), 0).is_none());
    assert!(dir.path().join("after.txt").exists());
}

#[test]
fn branch_switch_preserves_dirty_files_and_reports_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    std::fs::write(dir.path().join("file.txt"), "base\n").unwrap();
    save(dir.path(), "base");
    let original = repo.head().unwrap().shorthand().unwrap().to_owned();
    run(
        dir.path(),
        json!({"operation": "createBranch", "branch": "feature/中文"}),
    )
    .unwrap();
    std::fs::write(dir.path().join("file.txt"), "feature\n").unwrap();
    save(dir.path(), "feature");
    run(
        dir.path(),
        json!({"operation": "switchBranch", "branch": original}),
    )
    .unwrap();
    std::fs::write(dir.path().join("file.txt"), "dirty\n").unwrap();
    assert!(run(
        dir.path(),
        json!({"operation": "switchBranch", "branch": "feature/中文"})
    )
    .is_err());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
        "dirty\n"
    );
    assert_eq!(repo.head().unwrap().shorthand(), Some(original.as_str()));
    assert!(run(
        dir.path(),
        json!({"operation": "createBranch", "branch": "--force"})
    )
    .is_err());
    assert!(run(
        dir.path(),
        json!({"operation": "switchBranch", "branch": "missing"})
    )
    .is_err());
}

#[test]
fn rejects_invalid_paths_and_missing_remote_and_detached_push() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    for file in ["../outside", ".git/config", "C:\\outside", "/outside"] {
        assert!(run(dir.path(), json!({"operation": "stage", "files": [file]})).is_err());
    }
    assert!(run(dir.path(), json!({"operation": "fetch"})).is_err());
    std::fs::write(dir.path().join("file.txt"), "base\n").unwrap();
    save(dir.path(), "base");
    assert!(run(dir.path(), json!({"operation": "pull"})).is_err());
    assert!(run(dir.path(), json!({"operation": "push"})).is_err());
    repo.set_head_detached(repo.head().unwrap().target().unwrap())
        .unwrap();
    assert!(run(dir.path(), json!({"operation": "push"})).is_err());
}

#[test]
fn local_remote_fetch_pull_and_push_set_upstream_and_refuse_divergence() {
    let dir = tempfile::tempdir().unwrap();
    let remote_path = dir.path().join("remote.git");
    let remote = Repository::init_bare(&remote_path).unwrap();
    let a_path = dir.path().join("a");
    let a = setup(&a_path);
    a.remote("origin", remote_path.to_str().unwrap()).unwrap();
    std::fs::write(a_path.join("base.txt"), "base\n").unwrap();
    save(&a_path, "base");
    run(&a_path, json!({"operation": "push"})).unwrap();
    let branch = a.head().unwrap().shorthand().unwrap().to_owned();
    remote.set_head(&format!("refs/heads/{branch}")).unwrap();
    assert!(a
        .find_branch(&branch, git2::BranchType::Local)
        .unwrap()
        .upstream()
        .is_ok());
    let b_path = dir.path().join("b");
    let b = Repository::clone(remote_path.to_str().unwrap(), &b_path).unwrap();
    configure(&b);
    std::fs::write(b_path.join("remote.txt"), "remote\n").unwrap();
    save(&b_path, "remote update");
    run(&b_path, json!({"operation": "push"})).unwrap();
    run(&a_path, json!({"operation": "fetch"})).unwrap();
    assert_eq!(
        read_repository(a_path.to_str().unwrap(), true, 10)
            .unwrap()
            .behind,
        1
    );
    std::fs::write(a_path.join("dirty.txt"), "dirty\n").unwrap();
    assert!(run(&a_path, json!({"operation": "pull"})).is_err());
    std::fs::remove_file(a_path.join("dirty.txt")).unwrap();
    run(&a_path, json!({"operation": "pull"})).unwrap();
    assert!(a_path.join("remote.txt").exists());
    std::fs::write(a_path.join("local.txt"), "local\n").unwrap();
    save(&a_path, "local update");
    let before = a.head().unwrap().target().unwrap();
    std::fs::write(b_path.join("another.txt"), "other\n").unwrap();
    save(&b_path, "divergence");
    run(&b_path, json!({"operation": "push"})).unwrap();
    assert!(run(&a_path, json!({"operation": "push"})).is_err());
    assert!(run(&a_path, json!({"operation": "pull"})).is_err());
    assert_eq!(a.head().unwrap().target(), Some(before));
    assert_eq!(
        std::fs::read_to_string(a_path.join("local.txt")).unwrap(),
        "local\n"
    );
}

#[test]
fn discard_all_restores_tracked_and_removes_untracked_but_keeps_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    std::fs::write(dir.path().join(".gitignore"), "ignored.txt\n").unwrap();
    let head = write_save(dir.path(), "file.txt", "base\n", "base");
    std::fs::write(dir.path().join("file.txt"), "staged\n").unwrap();
    run(
        dir.path(),
        json!({"operation":"stage", "files":["file.txt"]}),
    )
    .unwrap();
    std::fs::write(dir.path().join("file.txt"), "unstaged\n").unwrap();
    std::fs::write(dir.path().join("new.txt"), "new").unwrap();
    std::fs::write(dir.path().join("ignored.txt"), "keep").unwrap();
    run(
        dir.path(),
        json!({"operation":"discardAll", "expectedHead": head.to_string()}),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file.txt")).unwrap(),
        "base\n"
    );
    assert!(!dir.path().join("new.txt").exists());
    assert!(dir.path().join("ignored.txt").exists());
    assert_eq!(repo.head().unwrap().target(), Some(head));
}

#[test]
fn discard_all_works_before_first_commit() {
    let dir = tempfile::tempdir().unwrap();
    let repo = setup(dir.path());
    std::fs::write(dir.path().join("new.txt"), "new").unwrap();
    run(
        dir.path(),
        json!({"operation":"stage", "files":["new.txt"]}),
    )
    .unwrap();
    run(dir.path(), json!({"operation":"discardAll"})).unwrap();
    assert!(!dir.path().join("new.txt").exists());
    assert!(repo.index().unwrap().is_empty());
}

#[test]
fn delete_branch_checks_reviewed_tips_and_optionally_deletes_origin() {
    let dir = tempfile::tempdir().unwrap();
    let remote = Repository::init_bare(dir.path().join("remote.git")).unwrap();
    let path = dir.path().join("local");
    let repo = setup(&path);
    let oid = write_save(&path, "file", "base", "base");
    let commit = repo.find_commit(oid).unwrap();
    repo.remote("origin", dir.path().join("remote.git").to_str().unwrap())
        .unwrap();
    repo.branch("feature/test", &commit, false).unwrap();
    assert!(std::process::Command::new("git")
        .current_dir(&path)
        .args([
            "push",
            "origin",
            "refs/heads/feature/test:refs/heads/feature/test"
        ])
        .status()
        .unwrap()
        .success());
    let req = |local: String, remote: String| json!({"operation":"deleteBranch", "branch":"feature/test", "expectedLocalOid":local, "deleteRemote":true, "oid":remote});
    assert!(run(
        &path,
        req(
            "0000000000000000000000000000000000000000".into(),
            oid.to_string()
        )
    )
    .is_err());
    assert!(run(
        &path,
        req(
            oid.to_string(),
            "0000000000000000000000000000000000000000".into()
        )
    )
    .is_err());
    assert!(repo
        .find_branch("feature/test", git2::BranchType::Local)
        .is_ok());
    run(&path, req(oid.to_string(), oid.to_string())).unwrap();
    assert!(repo
        .find_branch("feature/test", git2::BranchType::Local)
        .is_err());
    assert!(remote.find_reference("refs/heads/feature/test").is_err());
    let current = repo.head().unwrap().shorthand().unwrap().to_owned();
    assert!(run(
        &path,
        json!({"operation":"deleteBranch", "branch":current, "expectedLocalOid":oid.to_string()})
    )
    .is_err());
}

fn git_cli(cwd: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .current_dir(cwd)
        .args(["-c", "core.hooksPath=unused-test-hooks"])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

/// Returns (upstream working repo, local clone).
fn sync_fixture(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let upstream = dir.join("upstream");
    setup(&upstream);
    write_save(&upstream, "file.txt", "base\n", "base");
    let local = dir.join("local");
    git_cli(
        dir,
        &[
            "-c",
            "core.autocrlf=false",
            "clone",
            "-q",
            "--config",
            "core.autocrlf=false",
            upstream.to_str().unwrap(),
            local.to_str().unwrap(),
        ],
    );
    configure(&Repository::open(&local).unwrap());
    (upstream, local)
}

#[test]
fn sync_project_fast_forwards_clean_branch() {
    let dir = tempfile::tempdir().unwrap();
    let (upstream, local) = sync_fixture(dir.path());
    let latest = write_save(&upstream, "file.txt", "latest\n", "latest");
    let outcome = sync_project(local.to_str().unwrap()).unwrap();
    assert_eq!(outcome.status, SyncStatus::Updated, "{}", outcome.message);
    assert_eq!(head(&local), latest);
    assert_eq!(
        std::fs::read_to_string(local.join("file.txt")).unwrap(),
        "latest\n"
    );
    let again = sync_project(local.to_str().unwrap()).unwrap();
    assert_eq!(again.status, SyncStatus::UpToDate);
}

#[test]
fn sync_project_only_fetches_when_worktree_is_dirty_or_diverged() {
    let dir = tempfile::tempdir().unwrap();
    let (upstream, local) = sync_fixture(dir.path());
    let base = head(&local);
    let latest = write_save(&upstream, "file.txt", "latest\n", "latest");
    std::fs::write(local.join("file.txt"), "dirty\n").unwrap();
    let outcome = sync_project(local.to_str().unwrap()).unwrap();
    assert_eq!(outcome.status, SyncStatus::FetchedOnly);
    assert_eq!(head(&local), base);
    assert_eq!(
        std::fs::read_to_string(local.join("file.txt")).unwrap(),
        "dirty\n"
    );
    let repo = Repository::open(&local).unwrap();
    let tracking = repo
        .find_branch(
            &format!("origin/{}", repo.head().unwrap().shorthand().unwrap()),
            git2::BranchType::Remote,
        )
        .unwrap();
    assert_eq!(tracking.get().target(), Some(latest));
    write_save(&local, "other.txt", "mine\n", "local work");
    let diverged = sync_project(local.to_str().unwrap()).unwrap();
    assert_eq!(diverged.status, SyncStatus::FetchedOnly);
    assert!(diverged.message.contains("分歧"), "{}", diverged.message);
}

#[test]
fn sync_project_skips_without_remote_and_reports_missing_upstream() {
    let dir = tempfile::tempdir().unwrap();
    setup(dir.path());
    write_save(dir.path(), "file.txt", "base\n", "base");
    let outcome = sync_project(dir.path().to_str().unwrap()).unwrap();
    assert_eq!(outcome.status, SyncStatus::Skipped);

    let (_, local) = sync_fixture(&dir.path().join("nested"));
    git_cli(&local, &["switch", "-q", "-c", "no-upstream"]);
    let outcome = sync_project(local.to_str().unwrap()).unwrap();
    assert_eq!(outcome.status, SyncStatus::FetchedOnly);
    assert_eq!(outcome.branch.as_deref(), Some("no-upstream"));
}
