//! Project candidate discovery and deduplication for the new-pane launch flow.
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
};

use serde::Serialize;

use crate::{
    herdr::Agent,
    store::{Binding, LaunchPreset},
    tasks::TaskSnapshot,
};

const MAX_LOCAL_REPOS: usize = 500;
const MAX_CANDIDATES: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectSource {
    Local,
    TaskServer,
    Pane,
    Preset,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectCandidate {
    /// Short display name and default pane name base (e.g. `agent-talkd`).
    pub name: String,
    /// Canonical `owner/repo` or `task-server` project identifier when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Resolved absolute working directory path when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Deduplicated sources in canonical order.
    pub sources: Vec<ProjectSource>,
    /// Number of live Herdr panes currently running in this project/cwd.
    pub active_panes: usize,
    /// Number of runnable `ready` tasks in `task-server` for this project.
    pub ready_tasks: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalRepo {
    pub name: String,
    pub project: Option<String>,
    pub cwd: String,
}

fn normalize_path_str(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.starts_with('/') {
        return None;
    }
    let stripped = trimmed.trim_end_matches('/');
    if stripped.is_empty() {
        Some("/".to_owned())
    } else {
        Some(stripped.to_owned())
    }
}

fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

fn is_skipped_dir(name: &str) -> bool {
    is_hidden(name)
        || matches!(
            name,
            "node_modules" | "target" | "__pycache__" | "vendor" | "dist" | "build"
        )
}

fn has_git_marker(dir: &Path) -> bool {
    dir.join(".git").exists()
}

fn has_bare_marker(dir: &Path) -> bool {
    dir.join(".bare").is_dir()
}

fn read_head_branch(bare_dir: &Path) -> Option<String> {
    let head = fs::read_to_string(bare_dir.join("HEAD")).ok()?;
    let trimmed = head.trim();
    let reference = trimmed.strip_prefix("ref:")?.trim();
    let branch = reference.strip_prefix("refs/heads/")?.trim();
    if branch.is_empty() || branch.contains('/') || branch.contains("..") {
        return None;
    }
    Some(branch.to_owned())
}

fn sorted_child_dirs(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut children = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if is_skipped_dir(&name) {
            continue;
        }
        children.push((name, entry.path()));
    }
    children.sort_by(|a, b| a.0.cmp(&b.0));
    children
}

/// Resolve the default worktree directory inside a bare+worktree repository container.
fn resolve_bare_worktree(container: &Path) -> PathBuf {
    for preferred in ["main", "master"] {
        let candidate = container.join(preferred);
        if candidate.is_dir() {
            return candidate;
        }
    }
    if let Some(branch) = read_head_branch(&container.join(".bare")) {
        let candidate = container.join(branch);
        if candidate.is_dir() {
            return candidate;
        }
    }
    let children = sorted_child_dirs(container);
    if let Some((_, path)) = children.iter().find(|(_, path)| has_git_marker(path)) {
        return path.clone();
    }
    if let Some((_, path)) = children.first() {
        return path.clone();
    }
    container.to_path_buf()
}

/// Resolve a directory as a repository worktree if it is a `.bare` container, a `.git` repo,
/// or a container whose `main` / `master` child directory holds `.git`.
fn resolve_repo_cwd(dir: &Path) -> Option<PathBuf> {
    if has_bare_marker(dir) {
        return Some(resolve_bare_worktree(dir));
    }
    if has_git_marker(dir) {
        return Some(dir.to_path_buf());
    }
    for preferred in ["main", "master"] {
        let candidate = dir.join(preferred);
        if candidate.is_dir() && has_git_marker(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Scan `projects_root` (up to `<owner>/<repo>` + bare/main worktree) for local Git repositories.
#[must_use]
pub fn scan_local_repos(projects_root: &Path) -> Vec<LocalRepo> {
    if !projects_root.is_dir() {
        return Vec::new();
    }
    let mut repos = Vec::new();
    for (top_name, top_path) in sorted_child_dirs(projects_root) {
        if repos.len() >= MAX_LOCAL_REPOS {
            break;
        }
        // Check `.bare` or direct `.git` at `<root>/<repo>`.
        if let Some(cwd_path) = resolve_repo_cwd(&top_path) {
            if let Some(cwd) = cwd_path.to_str().and_then(normalize_path_str) {
                repos.push(LocalRepo {
                    name: top_name.clone(),
                    project: Some(top_name),
                    cwd,
                });
            }
            continue;
        }
        // Otherwise treat `<root>/<owner>/<repo>`.
        for (repo_name, repo_path) in sorted_child_dirs(&top_path) {
            if repos.len() >= MAX_LOCAL_REPOS {
                break;
            }
            if let Some(cwd_path) = resolve_repo_cwd(&repo_path)
                && let Some(cwd) = cwd_path.to_str().and_then(normalize_path_str)
            {
                repos.push(LocalRepo {
                    name: repo_name.clone(),
                    project: Some(format!("{top_name}/{repo_name}")),
                    cwd,
                });
            }
        }
    }
    repos
}

/// Derive a meaningful short display name from a filesystem path.
/// If the leaf is `main` or `master`, prefer its parent directory name.
#[must_use]
pub fn derive_name_from_cwd(cwd: &str) -> String {
    let trimmed = cwd.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return "root".to_owned();
    }
    let parts: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    match parts.as_slice() {
        [] => "root".to_owned(),
        [only] => (*only).to_owned(),
        [.., parent, leaf]
            if leaf.eq_ignore_ascii_case("main") || leaf.eq_ignore_ascii_case("master") =>
        {
            (*parent).to_owned()
        }
        [.., leaf] => (*leaf).to_owned(),
    }
}

/// Infer `(name, project)` from a `cwd` relative to `projects_root` when possible.
fn infer_from_cwd(cwd: &str, projects_root: &Path) -> (String, Option<String>) {
    if let Ok(rel) = Path::new(cwd).strip_prefix(projects_root) {
        let parts: Vec<&str> = rel
            .components()
            .filter_map(|c| c.as_os_str().to_str())
            .filter(|s| !s.is_empty())
            .collect();
        match parts.as_slice() {
            [owner, repo, branch]
                if branch.eq_ignore_ascii_case("main") || branch.eq_ignore_ascii_case("master") =>
            {
                return ((*repo).to_owned(), Some(format!("{owner}/{repo}")));
            }
            [repo, branch]
                if branch.eq_ignore_ascii_case("main") || branch.eq_ignore_ascii_case("master") =>
            {
                return ((*repo).to_owned(), Some((*repo).to_owned()));
            }
            [owner, repo, ..] => {
                if projects_root.join(owner).join(repo).join(".bare").is_dir() || parts.len() == 2 {
                    return ((*repo).to_owned(), Some(format!("{owner}/{repo}")));
                }
            }
            [repo] => return ((*repo).to_owned(), Some((*repo).to_owned())),
            _ => {}
        }
    }
    (derive_name_from_cwd(cwd), None)
}

fn short_name_from_project(project: &str) -> String {
    project
        .trim()
        .rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(project.trim())
        .to_owned()
}

fn add_source(sources: &mut Vec<ProjectSource>, source: ProjectSource) {
    if !sources.contains(&source) {
        sources.push(source);
        sources.sort();
    }
}

fn find_binding_project(agent: &Agent, bindings: &[Binding]) -> Option<String> {
    if let Some(found) = bindings.iter().find(|b| b.target == agent.pane_id) {
        return found.project.clone();
    }
    if !agent.name.is_empty()
        && let Some(found) = bindings
            .iter()
            .find(|b| b.target.eq_ignore_ascii_case(&agent.name))
    {
        return found.project.clone();
    }
    None
}

struct CandidateIndex {
    items: Vec<ProjectCandidate>,
    by_cwd: HashMap<String, usize>,
    by_project_lower: HashMap<String, usize>,
}

impl CandidateIndex {
    fn new() -> Self {
        Self {
            items: Vec::new(),
            by_cwd: HashMap::new(),
            by_project_lower: HashMap::new(),
        }
    }

    fn seed_local(&mut self, local_repos: &[LocalRepo]) {
        for repo in local_repos {
            let Some(cwd) = normalize_path_str(&repo.cwd) else {
                continue;
            };
            if let Some(&idx) = self.by_cwd.get(&cwd) {
                add_source(&mut self.items[idx].sources, ProjectSource::Local);
                continue;
            }
            let idx = self.items.len();
            if let Some(ref proj) = repo.project {
                self.by_project_lower.insert(proj.to_ascii_lowercase(), idx);
            }
            self.by_cwd.insert(cwd.clone(), idx);
            self.items.push(ProjectCandidate {
                name: repo.name.clone(),
                project: repo.project.clone(),
                cwd: Some(cwd),
                sources: vec![ProjectSource::Local],
                active_panes: 0,
                ready_tasks: 0,
            });
        }
    }

    fn merge_agents(&mut self, projects_root: &Path, agents: &[Agent], bindings: &[Binding]) {
        for agent in agents {
            let Some(cwd) = normalize_path_str(&agent.cwd) else {
                continue;
            };
            let bound_project = agent
                .tasks
                .as_ref()
                .and_then(|t| t.project.clone())
                .or_else(|| find_binding_project(agent, bindings));

            if let Some(&idx) = self.by_cwd.get(&cwd) {
                let entry = &mut self.items[idx];
                add_source(&mut entry.sources, ProjectSource::Pane);
                entry.active_panes += 1;
                if entry.project.is_none()
                    && let Some(proj) = bound_project
                {
                    self.by_project_lower.insert(proj.to_ascii_lowercase(), idx);
                    entry.project = Some(proj);
                }
                continue;
            }

            let (inferred_name, inferred_project) = infer_from_cwd(&cwd, projects_root);
            let project = bound_project.or(inferred_project);
            let name = project
                .as_deref()
                .map_or(inferred_name, short_name_from_project);

            let idx = self.items.len();
            if let Some(ref proj) = project {
                self.by_project_lower
                    .entry(proj.to_ascii_lowercase())
                    .or_insert(idx);
            }
            self.by_cwd.insert(cwd.clone(), idx);
            self.items.push(ProjectCandidate {
                name,
                project,
                cwd: Some(cwd),
                sources: vec![ProjectSource::Pane],
                active_panes: 1,
                ready_tasks: 0,
            });
        }
    }

    fn merge_presets(&mut self, projects_root: &Path, presets: &[LaunchPreset]) {
        for preset in presets {
            let Some(cwd) = preset.cwd.as_deref().and_then(normalize_path_str) else {
                continue;
            };
            if let Some(&idx) = self.by_cwd.get(&cwd) {
                add_source(&mut self.items[idx].sources, ProjectSource::Preset);
                continue;
            }
            let (name, project) = infer_from_cwd(&cwd, projects_root);
            let idx = self.items.len();
            if let Some(ref proj) = project {
                self.by_project_lower
                    .entry(proj.to_ascii_lowercase())
                    .or_insert(idx);
            }
            self.by_cwd.insert(cwd.clone(), idx);
            self.items.push(ProjectCandidate {
                name,
                project,
                cwd: Some(cwd),
                sources: vec![ProjectSource::Preset],
                active_panes: 0,
                ready_tasks: 0,
            });
        }
    }

    fn merge_tasks(&mut self, projects_root: &Path, snapshot: &TaskSnapshot) {
        let mut task_projects: BTreeMap<String, (String, usize)> = BTreeMap::new();
        for task in &snapshot.tasks {
            let Some(project_name) = task
                .project
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let key = project_name.to_ascii_lowercase();
            let entry = task_projects
                .entry(key)
                .or_insert_with(|| (project_name.to_owned(), 0));
            if task.is_runnable_ready() {
                entry.1 += 1;
            }
        }

        let mut name_counts: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, candidate) in self.items.iter().enumerate() {
            name_counts
                .entry(candidate.name.to_ascii_lowercase())
                .or_default()
                .push(idx);
        }

        for (key, (project_name, ready_count)) in task_projects {
            if let Some(&idx) = self.by_project_lower.get(&key) {
                let entry = &mut self.items[idx];
                add_source(&mut entry.sources, ProjectSource::TaskServer);
                entry.ready_tasks += ready_count;
                continue;
            }
            if !project_name.contains('/')
                && let Some(matches) = name_counts.get(&key)
                && matches.len() == 1
            {
                let entry = &mut self.items[matches[0]];
                add_source(&mut entry.sources, ProjectSource::TaskServer);
                entry.ready_tasks += ready_count;
                continue;
            }
            let resolved_cwd = resolve_task_project_dir(projects_root, &project_name);
            if let Some(ref cwd) = resolved_cwd
                && let Some(&idx) = self.by_cwd.get(cwd)
            {
                let entry = &mut self.items[idx];
                add_source(&mut entry.sources, ProjectSource::TaskServer);
                entry.ready_tasks += ready_count;
                if entry.project.is_none() {
                    entry.project = Some(project_name);
                }
                continue;
            }
            let idx = self.items.len();
            if let Some(ref cwd) = resolved_cwd {
                self.by_cwd.insert(cwd.clone(), idx);
            }
            self.by_project_lower.insert(key, idx);
            self.items.push(ProjectCandidate {
                name: short_name_from_project(&project_name),
                project: Some(project_name),
                cwd: resolved_cwd,
                sources: vec![ProjectSource::TaskServer],
                active_panes: 0,
                ready_tasks: ready_count,
            });
        }
    }
}

fn sort_candidates(candidates: &mut [ProjectCandidate], home: &Path, projects_root: &Path) {
    let home_norm = home.to_str().and_then(normalize_path_str);
    let projects_norm = projects_root.to_str().and_then(normalize_path_str);
    let tier = |c: &ProjectCandidate| -> u8 {
        let Some(ref cwd) = c.cwd else {
            return 3;
        };
        if c.active_panes > 0 || c.ready_tasks > 0 {
            return 0;
        }
        let is_generic_root = home_norm.as_deref() == Some(cwd.as_str())
            || projects_norm.as_deref() == Some(cwd.as_str());
        if is_generic_root && c.sources == [ProjectSource::Preset] {
            return 2;
        }
        1
    };
    candidates.sort_by(|a, b| {
        tier(a)
            .cmp(&tier(b))
            .then_with(|| b.ready_tasks.cmp(&a.ready_tasks))
            .then_with(|| b.active_panes.cmp(&a.active_panes))
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.project.cmp(&b.project))
            .then_with(|| a.cwd.cmp(&b.cwd))
    });
}

/// Merge and deduplicate project candidates from local repos, live panes, launch presets,
/// and `task-server` tasks.
#[must_use]
pub fn collect_candidates(
    home: &Path,
    projects_root: &Path,
    local_repos: &[LocalRepo],
    agents: &[Agent],
    presets: &[LaunchPreset],
    bindings: &[Binding],
    task_snapshot: Option<&TaskSnapshot>,
) -> Vec<ProjectCandidate> {
    let mut index = CandidateIndex::new();
    index.seed_local(local_repos);
    index.merge_agents(projects_root, agents, bindings);
    index.merge_presets(projects_root, presets);
    if let Some(snapshot) = task_snapshot {
        index.merge_tasks(projects_root, snapshot);
    }
    sort_candidates(&mut index.items, home, projects_root);
    index.items.truncate(MAX_CANDIDATES);
    index.items
}

fn resolve_task_project_dir(projects_root: &Path, project_name: &str) -> Option<String> {
    if project_name.starts_with('/') || project_name.contains("..") || project_name.contains('\\') {
        return None;
    }
    let candidate = projects_root.join(project_name);
    if !candidate.is_dir() {
        return None;
    }
    let resolved = resolve_repo_cwd(&candidate).unwrap_or(candidate);
    resolved.to_str().and_then(normalize_path_str)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        herdr::Source,
        tasks::{RemoteTask, StatusCounts},
    };

    fn make_agent(pane_id: &str, name: &str, cwd: &str) -> Agent {
        Agent {
            pane_id: pane_id.into(),
            name: name.into(),
            workspace: "projects".into(),
            workspace_id: "w1".into(),
            tab_id: "w1:t1".into(),
            cwd: cwd.into(),
            harness: "agy".into(),
            status: "idle".into(),
            herdr_status: "idle".into(),
            session_id: "s1".into(),
            conversation: Source::Terminal,
            terminal_id: "t1".into(),
            agent_session: None,
            subagents: Vec::new(),
            preview: None,
            tasks: None,
        }
    }

    fn make_preset(id: &str, cwd: Option<&str>) -> LaunchPreset {
        LaunchPreset {
            id: id.into(),
            name: id.into(),
            kind: "agy".into(),
            args: Vec::new(),
            cwd: cwd.map(str::to_owned),
            label: None,
            order: 10,
        }
    }

    fn make_task(id: &str, status: &str, project: Option<&str>) -> RemoteTask {
        RemoteTask {
            id: id.into(),
            status: status.into(),
            title: format!("Task {id}"),
            project: project.map(str::to_owned),
            priority: 10,
            depends_on: Vec::new(),
            unresolved_depends_on: Vec::new(),
            tags: Vec::new(),
            updated_at: "2026-12-09T00:00:00Z".into(),
        }
    }

    #[test]
    fn scans_standard_bare_worktree_main_container_and_top_level_repos() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");

        // 1. Standard owner/repo/.git
        fs::create_dir_all(root.join("sunny-side/home-server/.git")).unwrap();

        // 2. Bare + main worktree (with .bare dir and .git file at parent)
        fs::create_dir_all(root.join("sunny-side/agent-talkd/.bare")).unwrap();
        fs::write(
            root.join("sunny-side/agent-talkd/.git"),
            "gitdir: ./.bare\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("sunny-side/agent-talkd/main")).unwrap();
        fs::write(
            root.join("sunny-side/agent-talkd/main/.git"),
            "gitdir: ../.bare/worktrees/main\n",
        )
        .unwrap();

        // 3. Bare + custom HEAD branch worktree (no main/master)
        fs::create_dir_all(root.join("sunny-side/custom-head/.bare")).unwrap();
        fs::write(
            root.join("sunny-side/custom-head/.bare/HEAD"),
            "ref: refs/heads/trunk\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("sunny-side/custom-head/trunk")).unwrap();

        // 4. Container owner/repo/main/.git (without .bare)
        fs::create_dir_all(root.join("sunny-side/orca-server/main/.git")).unwrap();

        // 5. Top-level repo root/<repo>/.git
        fs::create_dir_all(root.join("standalone-tool/.git")).unwrap();

        // 6. Hidden directory and non-repo directory must be ignored
        fs::create_dir_all(root.join("sunny-side/.worktrees/ignored/.git")).unwrap();
        fs::create_dir_all(root.join("sunny-side/not-a-repo/docs")).unwrap();

        let repos = scan_local_repos(&root);
        let summary: Vec<(&str, Option<&str>, String)> = repos
            .iter()
            .map(|r| {
                let rel = r
                    .cwd
                    .strip_prefix(root.to_str().unwrap())
                    .unwrap()
                    .to_owned();
                (r.name.as_str(), r.project.as_deref(), rel)
            })
            .collect();

        assert_eq!(
            summary,
            vec![
                (
                    "standalone-tool",
                    Some("standalone-tool"),
                    "/standalone-tool".to_owned(),
                ),
                (
                    "agent-talkd",
                    Some("sunny-side/agent-talkd"),
                    "/sunny-side/agent-talkd/main".to_owned(),
                ),
                (
                    "custom-head",
                    Some("sunny-side/custom-head"),
                    "/sunny-side/custom-head/trunk".to_owned(),
                ),
                (
                    "home-server",
                    Some("sunny-side/home-server"),
                    "/sunny-side/home-server".to_owned(),
                ),
                (
                    "orca-server",
                    Some("sunny-side/orca-server"),
                    "/sunny-side/orca-server/main".to_owned(),
                ),
            ],
            "discovers all supported git/bare layouts and ignores hidden/non-repo dirs"
        );
    }

    #[test]
    fn missing_projects_root_returns_empty_list() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        assert!(
            scan_local_repos(&missing).is_empty(),
            "missing root returns empty list cleanly"
        );
    }

    #[test]
    fn merges_and_deduplicates_local_panes_presets_and_task_server() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let root = home.join("projects");
        let talkd_cwd = root.join("sunny-side/agent-talkd/main");
        let home_srv_cwd = root.join("sunny-side/home-server");
        fs::create_dir_all(&talkd_cwd).unwrap();
        fs::create_dir_all(&home_srv_cwd).unwrap();

        let local = vec![
            LocalRepo {
                name: "agent-talkd".into(),
                project: Some("sunny-side/agent-talkd".into()),
                cwd: talkd_cwd.to_str().unwrap().into(),
            },
            LocalRepo {
                name: "home-server".into(),
                project: Some("sunny-side/home-server".into()),
                cwd: home_srv_cwd.to_str().unwrap().into(),
            },
        ];
        let agents = vec![
            make_agent("w1:p1", "agent-talkd", talkd_cwd.to_str().unwrap()),
            make_agent(
                "w1:p2",
                "agent-talkd-2",
                &format!("{}/", talkd_cwd.to_str().unwrap()),
            ),
            make_agent("w1:p3", "scratch", "/work/custom-app/main"),
        ];
        let presets = vec![make_preset("talkd", Some(talkd_cwd.to_str().unwrap()))];
        let bindings = vec![Binding {
            target: "w1:p3".into(),
            project: Some("acme/custom-app".into()),
            tag: None,
        }];
        let snapshot = TaskSnapshot {
            counts: StatusCounts::default(),
            tasks: vec![
                make_task("t1", "ready", Some("sunny-side/agent-talkd")),
                make_task("t2", "ready", Some("sunny-side/agent-talkd")),
                make_task("t3", "wip", Some("sunny-side/agent-talkd")),
                make_task("t4", "ready", Some("home-server")),
                make_task("t5", "ready", Some("acme/custom-app")),
            ],
        };

        let result = collect_candidates(
            home,
            &root,
            &local,
            &agents,
            &presets,
            &bindings,
            Some(&snapshot),
        );

        let top = &result[0];
        assert_eq!(
            (
                top.name.as_str(),
                top.project.as_deref(),
                top.active_panes,
                top.ready_tasks,
            ),
            ("agent-talkd", Some("sunny-side/agent-talkd"), 2, 2),
            "top candidate merges normalized panes and runnable ready tasks"
        );
        assert_eq!(
            top.sources,
            vec![
                ProjectSource::Local,
                ProjectSource::TaskServer,
                ProjectSource::Pane,
                ProjectSource::Preset,
            ],
            "deduplicates all 4 sources in canonical order"
        );

        let custom = result
            .iter()
            .find(|c| c.cwd.as_deref() == Some("/work/custom-app/main"))
            .expect("includes bound pane outside projects root");
        assert_eq!(
            (
                custom.name.as_str(),
                custom.project.as_deref(),
                custom.ready_tasks,
            ),
            ("custom-app", Some("acme/custom-app"), 1),
            "derives name, binding project, and task count"
        );

        let home_srv = result
            .iter()
            .find(|c| c.name == "home-server")
            .expect("includes home-server");
        assert_eq!(
            home_srv.ready_tasks, 1,
            "matches bare task-server project name to unique repo"
        );
    }

    #[test]
    fn ranks_generic_home_preset_and_unresolved_task_projects_after_real_projects() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let root = home.join("projects");
        let presets = vec![
            make_preset("agy", Some(home.to_str().unwrap())),
            make_preset("srv", Some("/srv/ops")),
        ];
        let snapshot = TaskSnapshot {
            counts: StatusCounts::default(),
            tasks: vec![make_task("t6", "ready", Some("org/remote-only"))],
        };

        let result = collect_candidates(home, &root, &[], &[], &presets, &[], Some(&snapshot));
        let srv_pos = result
            .iter()
            .position(|c| c.cwd.as_deref() == Some("/srv/ops"))
            .expect("includes custom preset cwd");
        let home_pos = result
            .iter()
            .position(|c| c.cwd.as_deref() == home.to_str())
            .expect("includes default preset home cwd");
        let remote_pos = result
            .iter()
            .position(|c| c.project.as_deref() == Some("org/remote-only"))
            .expect("includes unresolved task-server project");

        assert!(
            srv_pos < home_pos && home_pos < remote_pos,
            "sorts real preset before generic home preset before unresolved task-server project"
        );
        assert_eq!(result[remote_pos].cwd, None, "unresolved project omits cwd");
        assert_eq!(
            result[remote_pos].ready_tasks, 1,
            "preserves ready task count"
        );
    }

    #[test]
    fn derive_name_handles_main_master_and_root() {
        assert_eq!(
            derive_name_from_cwd("/home/user/projects/sunny-side/agent-talkd/main/"),
            "agent-talkd",
            "uses parent segment when leaf is main"
        );
        assert_eq!(
            derive_name_from_cwd("/work/legacy/master"),
            "legacy",
            "uses parent segment when leaf is master"
        );
        assert_eq!(
            derive_name_from_cwd("/work/moca"),
            "moca",
            "uses leaf segment for normal paths"
        );
        assert_eq!(
            derive_name_from_cwd("/"),
            "root",
            "handles filesystem root safely"
        );
    }
}
