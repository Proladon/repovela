use anyhow::{Context, Result};
use serde::Serialize;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use super::Project;

const MAX_DEPTH: usize = 5;
const MAX_VISITED: usize = 20_000;
const MAX_PROJECTS: usize = 1_000;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectScan {
    /// The selected folder is a repository root, so it should be added directly.
    pub repository: bool,
    pub projects: Vec<Project>,
}

fn is_repository(path: &Path) -> bool {
    // `.git` is a file for worktrees and submodules.
    path.join(".git").exists()
}

fn skipped(name: &str) -> bool {
    name.starts_with('.')
        || name.starts_with('$')
        || name == "node_modules"
        || name == "System Volume Information"
}

/// Finds repository roots below `path` without opening them, so ownership
/// problems surface later through the normal open flow.
pub fn scan_projects(path: &str) -> Result<ProjectScan> {
    let root = Path::new(path)
        .canonicalize()
        .context("無法讀取資料夾路徑。")?;
    if !root.is_dir() {
        anyhow::bail!("請選擇資料夾。");
    }
    if is_repository(&root) {
        return Ok(ProjectScan {
            repository: true,
            projects: Vec::new(),
        });
    }
    let mut projects = Vec::new();
    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::from([(root, 0)]);
    let mut visited = 0;
    while let Some((dir, depth)) = queue.pop_front() {
        visited += 1;
        if visited > MAX_VISITED || projects.len() >= MAX_PROJECTS {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue; // Unreadable folders should not abort the whole scan.
        };
        let mut children: Vec<_> = entries
            .flatten()
            .filter(|entry| {
                // Symlinks and junctions are not followed to avoid cycles.
                entry.file_type().is_ok_and(|kind| kind.is_dir())
                    && !skipped(&entry.file_name().to_string_lossy())
            })
            .map(|entry| entry.path())
            .collect();
        children.sort();
        for child in children {
            if is_repository(&child) {
                let name = child
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                projects.push(Project {
                    path: super::display_path(&child),
                    name,
                });
            } else if depth + 1 < MAX_DEPTH {
                queue.push_back((child, depth + 1));
            }
        }
    }
    projects.sort_by(|a, b| a.path.to_lowercase().cmp(&b.path.to_lowercase()));
    Ok(ProjectScan {
        repository: false,
        projects,
    })
}
