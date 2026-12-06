//! Persistent JSON storage for prompt snippets, launch presets, and task-server bindings.
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, DirBuilder},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tempfile::NamedTempFile;

use crate::herdr;

const MAX_ITEMS: usize = 512;
const MAX_TITLE_CHARS: usize = 120;
const MAX_CATEGORY_CHARS: usize = 64;
const MAX_ID_CHARS: usize = 64;
const MAX_LABEL_CHARS: usize = 64;
const MAX_TARGET_CHARS: usize = 256;
const MAX_PROJECT_CHARS: usize = 256;
const MAX_TAG_CHARS: usize = 128;
const MAX_CWD_BYTES: usize = 4096;
const MAX_VAR_CHARS: usize = 64;

const SNIPPETS_FILE: &str = "snippets.json";
const PRESETS_FILE: &str = "presets.json";
const BINDINGS_FILE: &str = "bindings.json";

static ID_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    Invalid(String),
    NotFound(String),
    Conflict(String),
    Io(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(msg) | Self::NotFound(msg) | Self::Conflict(msg) | Self::Io(msg) => {
                f.write_str(msg)
            }
        }
    }
}

impl std::error::Error for StoreError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    pub id: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub order: i32,
    #[serde(default)]
    pub variables: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnippetInput {
    #[serde(default)]
    pub id: Option<String>,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub order: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchPreset {
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub order: i32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub order: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    /// Pane ID (e.g. `w1:p2`) or pane/tab name (e.g. `agent-talkd`).
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindingInput {
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
}

struct StoreData {
    snippets: Vec<Snippet>,
    presets: Vec<LaunchPreset>,
    bindings: BTreeMap<String, Binding>,
}

pub struct Store {
    dir: PathBuf,
    data: Mutex<StoreData>,
}

/// Extract unique `{{var}}` placeholder names in order of appearance.
#[must_use]
pub fn extract_variables(body: &str) -> Vec<String> {
    let mut vars = Vec::new();
    let mut seen = HashSet::new();
    let mut rest = body;
    while let Some(start) = rest.find("{{") {
        let after_open = &rest[start + 2..];
        let Some(end) = after_open.find("}}") else {
            break;
        };
        let candidate = &after_open[..end];
        if !candidate.is_empty()
            && candidate.len() <= MAX_VAR_CHARS
            && candidate
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            && seen.insert(candidate.to_owned())
        {
            vars.push(candidate.to_owned());
        }
        rest = &after_open[end + 2..];
    }
    vars
}

fn default_snippets() -> Vec<Snippet> {
    let entries = [
        (
            "task-work-assigned",
            "この担当のタスクを全部片付けて",
            "この担当のタスクを全て片付けてください。",
            "タスク",
            10,
        ),
        (
            "task-work-target",
            "指定ラベルのタスクを全部片付けて",
            "{{task}} のタスクを全て片付けてください。",
            "タスク",
            20,
        ),
        (
            "review-diff",
            "今の差分をレビュー",
            "今の差分をレビューして、不具合・抜け漏れ・改善点があれば教えてください。",
            "レビュー",
            30,
        ),
        (
            "investigate-and-fix",
            "原因を調べて直して",
            "原因を調べて最小の変更で直し、テストと lint まで通してください。",
            "修正",
            40,
        ),
        (
            "create-task",
            "この仕事をタスク化して",
            "この内容を要件と完了条件に整理して task-server に登録してください（対象: {{repo}}）。",
            "タスク",
            50,
        ),
        (
            "sync-branch",
            "ブランチを最新に揃えて",
            "{{repo}} の {{branch}} を既定ブランチの最新へ載せ直して、テストを通してください。",
            "Git",
            60,
        ),
    ];
    entries
        .into_iter()
        .map(|(id, title, body, category, order)| Snippet {
            id: id.into(),
            title: title.into(),
            body: body.into(),
            category: category.into(),
            order,
            variables: extract_variables(body),
        })
        .collect()
}

fn default_presets(default_cwd: &Path) -> Vec<LaunchPreset> {
    let cwd = default_cwd
        .to_str()
        .filter(|path| path.starts_with('/') && path.len() <= MAX_CWD_BYTES)
        .map(str::to_owned);
    vec![
        LaunchPreset {
            id: "agy".into(),
            name: "Antigravity CLI (agy)".into(),
            kind: "agy".into(),
            args: Vec::new(),
            cwd: cwd.clone(),
            label: None,
            order: 10,
        },
        LaunchPreset {
            id: "codex".into(),
            name: "Codex".into(),
            kind: "codex".into(),
            args: Vec::new(),
            cwd: cwd.clone(),
            label: None,
            order: 20,
        },
        LaunchPreset {
            id: "claude".into(),
            name: "Claude Code".into(),
            kind: "claude".into(),
            args: Vec::new(),
            cwd: cwd.clone(),
            label: None,
            order: 30,
        },
        LaunchPreset {
            id: "claude-skip-permissions".into(),
            name: "Claude Code (権限確認なし)".into(),
            kind: "claude".into(),
            args: vec!["--dangerously-skip-permissions".into()],
            cwd,
            label: Some("auto".into()),
            order: 40,
        },
    ]
}

fn ensure_dir(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

fn read_json_optional<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => {
            let parsed = serde_json::from_slice(&bytes)
                .with_context(|| format!("invalid JSON in {}", path.display()))?;
            Ok(Some(parsed))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
    }
}

fn write_json_atomic<T: Serialize>(dir: &Path, file_name: &str, value: &T) -> io::Result<()> {
    ensure_dir(dir)?;
    let target = dir.join(file_name);
    let mut staged = NamedTempFile::new_in(dir)?;
    staged
        .as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    staged.write_all(&bytes)?;
    staged.write_all(b"\n")?;
    staged.as_file().sync_all()?;
    staged.persist(target).map_err(|err| err.error)?;
    Ok(())
}

fn validate_id(id: &str) -> std::result::Result<String, StoreError> {
    let trimmed = id.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_ID_CHARS
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(StoreError::Invalid(
            "ID は 1〜64 文字の英数字・ハイフン・アンダースコアで指定してください".into(),
        ));
    }
    Ok(trimmed.to_owned())
}

fn generate_id(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{nanos:x}-{seq:x}")
}

fn validate_single_line(
    value: &str,
    max_chars: usize,
    allow_empty: bool,
    message: &str,
) -> std::result::Result<String, StoreError> {
    let trimmed = value.trim();
    if (!allow_empty && trimmed.is_empty())
        || trimmed.chars().count() > max_chars
        || trimmed.chars().any(char::is_control)
    {
        return Err(StoreError::Invalid(message.into()));
    }
    Ok(trimmed.to_owned())
}

fn normalize_optional_line(
    value: Option<String>,
    max_chars: usize,
    message: &str,
) -> std::result::Result<Option<String>, StoreError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if trimmed.chars().count() > max_chars || trimmed.chars().any(char::is_control) {
                return Err(StoreError::Invalid(message.into()));
            }
            Ok(Some(trimmed.to_owned()))
        }
    }
}

fn normalize_optional_cwd(
    value: Option<String>,
) -> std::result::Result<Option<String>, StoreError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if !trimmed.starts_with('/')
                || trimmed.len() > MAX_CWD_BYTES
                || trimmed.chars().any(char::is_control)
            {
                return Err(StoreError::Invalid(
                    "既定の作業ディレクトリは絶対パスで指定してください".into(),
                ));
            }
            Ok(Some(trimmed.to_owned()))
        }
    }
}

fn sort_snippets(snippets: &mut [Snippet]) {
    snippets.sort_by(|a, b| {
        a.order
            .cmp(&b.order)
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.id.cmp(&b.id))
    });
}

fn sort_presets(presets: &mut [LaunchPreset]) {
    presets.sort_by(|a, b| {
        a.order
            .cmp(&b.order)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.id.cmp(&b.id))
    });
}

fn build_snippet(id: String, input: SnippetInput) -> std::result::Result<Snippet, StoreError> {
    let title = validate_single_line(
        &input.title,
        MAX_TITLE_CHARS,
        false,
        "タイトルは 1〜120 文字の 1 行で指定してください",
    )?;
    if herdr::validate_message(&input.body).is_err() {
        return Err(StoreError::Invalid(
            "本文は空でない 32 KiB 以内のテキストで、制御文字を含めないでください".into(),
        ));
    }
    let category = match input.category {
        Some(cat) => validate_single_line(
            &cat,
            MAX_CATEGORY_CHARS,
            true,
            "カテゴリは 64 文字以内の 1 行で指定してください",
        )?,
        None => String::new(),
    };
    let variables = extract_variables(&input.body);
    Ok(Snippet {
        id,
        title,
        body: input.body,
        category,
        order: input.order.unwrap_or(0),
        variables,
    })
}

fn build_preset(id: String, input: PresetInput) -> std::result::Result<LaunchPreset, StoreError> {
    let name = validate_single_line(
        &input.name,
        MAX_TITLE_CHARS,
        false,
        "プリセット名は 1〜120 文字の 1 行で指定してください",
    )?;
    let kind = input.kind.trim().to_owned();
    if herdr::validate_name(&kind, false).is_err() {
        return Err(StoreError::Invalid(
            "CLI 種別は 1〜64 文字の 1 行で指定してください".into(),
        ));
    }
    if herdr::validate_args(&input.args).is_err() {
        return Err(StoreError::Invalid(
            "追加引数は最大 64 個、制御文字なしの文字列で指定してください".into(),
        ));
    }
    let cwd = normalize_optional_cwd(input.cwd)?;
    let label = normalize_optional_line(
        input.label,
        MAX_LABEL_CHARS,
        "ラベルは 64 文字以内の 1 行で指定してください",
    )?;
    Ok(LaunchPreset {
        id,
        name,
        kind,
        args: input.args,
        cwd,
        label,
        order: input.order.unwrap_or(0),
    })
}

fn lock_data(data: &Mutex<StoreData>) -> std::sync::MutexGuard<'_, StoreData> {
    data.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Store {
    /// Open (and seed on first run) the JSON store under `dir`.
    /// # Errors
    /// Returns an error if the directory cannot be created or existing JSON files cannot be parsed.
    pub fn open(dir: PathBuf, default_cwd: &Path) -> Result<Self> {
        ensure_dir(&dir).with_context(|| format!("cannot create data dir {}", dir.display()))?;

        let mut snippets = if let Some(mut loaded) =
            read_json_optional::<Vec<Snippet>>(&dir.join(SNIPPETS_FILE))?
        {
            for snippet in &mut loaded {
                snippet.variables = extract_variables(&snippet.body);
            }
            loaded
        } else {
            let seeded = default_snippets();
            write_json_atomic(&dir, SNIPPETS_FILE, &seeded)
                .with_context(|| format!("cannot write {SNIPPETS_FILE}"))?;
            seeded
        };
        sort_snippets(&mut snippets);

        let mut presets = if let Some(loaded) =
            read_json_optional::<Vec<LaunchPreset>>(&dir.join(PRESETS_FILE))?
        {
            loaded
        } else {
            let seeded = default_presets(default_cwd);
            write_json_atomic(&dir, PRESETS_FILE, &seeded)
                .with_context(|| format!("cannot write {PRESETS_FILE}"))?;
            seeded
        };
        sort_presets(&mut presets);

        let bindings_vec =
            read_json_optional::<Vec<Binding>>(&dir.join(BINDINGS_FILE))?.unwrap_or_default();
        let mut bindings = BTreeMap::new();
        for binding in bindings_vec {
            bindings.insert(binding.target.clone(), binding);
        }

        Ok(Self {
            dir,
            data: Mutex::new(StoreData {
                snippets,
                presets,
                bindings,
            }),
        })
    }

    #[must_use]
    pub fn list_snippets(&self) -> Vec<Snippet> {
        lock_data(&self.data).snippets.clone()
    }

    /// # Errors
    /// Returns `StoreError::Invalid`, `StoreError::Conflict`, or `StoreError::Io`.
    pub fn create_snippet(&self, input: SnippetInput) -> std::result::Result<Snippet, StoreError> {
        let mut guard = lock_data(&self.data);
        if guard.snippets.len() >= MAX_ITEMS {
            return Err(StoreError::Invalid(
                "スニペット数の上限に達しています".into(),
            ));
        }
        let id = match input.id.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => validate_id(raw)?,
            _ => generate_id("snip"),
        };
        if guard.snippets.iter().any(|item| item.id == id) {
            return Err(StoreError::Conflict(
                "同じ ID のスニペットが既にあります".into(),
            ));
        }
        let snippet = build_snippet(id, input)?;
        let mut next = guard.snippets.clone();
        next.push(snippet.clone());
        sort_snippets(&mut next);
        write_json_atomic(&self.dir, SNIPPETS_FILE, &next)
            .map_err(|err| StoreError::Io(err.to_string()))?;
        guard.snippets = next;
        Ok(snippet)
    }

    /// # Errors
    /// Returns `StoreError::Invalid`, `StoreError::NotFound`, or `StoreError::Io`.
    pub fn update_snippet(
        &self,
        id: &str,
        input: SnippetInput,
    ) -> std::result::Result<Snippet, StoreError> {
        let id = validate_id(id)?;
        let mut guard = lock_data(&self.data);
        let Some(index) = guard.snippets.iter().position(|item| item.id == id) else {
            return Err(StoreError::NotFound("スニペットが見つかりません".into()));
        };
        let snippet = build_snippet(id, input)?;
        let mut next = guard.snippets.clone();
        next[index] = snippet.clone();
        sort_snippets(&mut next);
        write_json_atomic(&self.dir, SNIPPETS_FILE, &next)
            .map_err(|err| StoreError::Io(err.to_string()))?;
        guard.snippets = next;
        Ok(snippet)
    }

    /// # Errors
    /// Returns `StoreError::NotFound` or `StoreError::Io`.
    pub fn delete_snippet(&self, id: &str) -> std::result::Result<(), StoreError> {
        let mut guard = lock_data(&self.data);
        let Some(index) = guard.snippets.iter().position(|item| item.id == id) else {
            return Err(StoreError::NotFound("スニペットが見つかりません".into()));
        };
        let mut next = guard.snippets.clone();
        next.remove(index);
        write_json_atomic(&self.dir, SNIPPETS_FILE, &next)
            .map_err(|err| StoreError::Io(err.to_string()))?;
        guard.snippets = next;
        Ok(())
    }

    #[must_use]
    pub fn list_presets(&self) -> Vec<LaunchPreset> {
        lock_data(&self.data).presets.clone()
    }

    #[must_use]
    pub fn get_preset(&self, id: &str) -> Option<LaunchPreset> {
        lock_data(&self.data)
            .presets
            .iter()
            .find(|item| item.id == id)
            .cloned()
    }

    /// # Errors
    /// Returns `StoreError::Invalid`, `StoreError::Conflict`, or `StoreError::Io`.
    pub fn create_preset(
        &self,
        input: PresetInput,
    ) -> std::result::Result<LaunchPreset, StoreError> {
        let mut guard = lock_data(&self.data);
        if guard.presets.len() >= MAX_ITEMS {
            return Err(StoreError::Invalid(
                "プリセット数の上限に達しています".into(),
            ));
        }
        let id = match input.id.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => validate_id(raw)?,
            _ => generate_id("preset"),
        };
        if guard.presets.iter().any(|item| item.id == id) {
            return Err(StoreError::Conflict(
                "同じ ID のプリセットが既にあります".into(),
            ));
        }
        let preset = build_preset(id, input)?;
        let mut next = guard.presets.clone();
        next.push(preset.clone());
        sort_presets(&mut next);
        write_json_atomic(&self.dir, PRESETS_FILE, &next)
            .map_err(|err| StoreError::Io(err.to_string()))?;
        guard.presets = next;
        Ok(preset)
    }

    /// # Errors
    /// Returns `StoreError::Invalid`, `StoreError::NotFound`, or `StoreError::Io`.
    pub fn update_preset(
        &self,
        id: &str,
        input: PresetInput,
    ) -> std::result::Result<LaunchPreset, StoreError> {
        let id = validate_id(id)?;
        let mut guard = lock_data(&self.data);
        let Some(index) = guard.presets.iter().position(|item| item.id == id) else {
            return Err(StoreError::NotFound("プリセットが見つかりません".into()));
        };
        let preset = build_preset(id, input)?;
        let mut next = guard.presets.clone();
        next[index] = preset.clone();
        sort_presets(&mut next);
        write_json_atomic(&self.dir, PRESETS_FILE, &next)
            .map_err(|err| StoreError::Io(err.to_string()))?;
        guard.presets = next;
        Ok(preset)
    }

    /// # Errors
    /// Returns `StoreError::NotFound` or `StoreError::Io`.
    pub fn delete_preset(&self, id: &str) -> std::result::Result<(), StoreError> {
        let mut guard = lock_data(&self.data);
        let Some(index) = guard.presets.iter().position(|item| item.id == id) else {
            return Err(StoreError::NotFound("プリセットが見つかりません".into()));
        };
        let mut next = guard.presets.clone();
        next.remove(index);
        write_json_atomic(&self.dir, PRESETS_FILE, &next)
            .map_err(|err| StoreError::Io(err.to_string()))?;
        guard.presets = next;
        Ok(())
    }

    #[must_use]
    pub fn list_bindings(&self) -> Vec<Binding> {
        lock_data(&self.data).bindings.values().cloned().collect()
    }

    /// # Errors
    /// Returns `StoreError::Invalid` or `StoreError::Io`.
    pub fn put_binding(
        &self,
        target: &str,
        project: Option<String>,
        tag: Option<String>,
    ) -> std::result::Result<Binding, StoreError> {
        let target = validate_single_line(
            target,
            MAX_TARGET_CHARS,
            false,
            "対象の pane ID または名前を指定してください",
        )?;
        let project = normalize_optional_line(
            project,
            MAX_PROJECT_CHARS,
            "project 名は 256 文字以内の 1 行で指定してください",
        )?;
        let tag = normalize_optional_line(
            tag,
            MAX_TAG_CHARS,
            "tag 名は 128 文字以内の 1 行で指定してください",
        )?;
        if project.is_none() && tag.is_none() {
            return Err(StoreError::Invalid(
                "project または tag のいずれかを指定してください".into(),
            ));
        }
        let mut guard = lock_data(&self.data);
        if !guard.bindings.contains_key(&target) && guard.bindings.len() >= MAX_ITEMS {
            return Err(StoreError::Invalid("紐付け数の上限に達しています".into()));
        }
        let binding = Binding {
            target: target.clone(),
            project,
            tag,
        };
        let mut next = guard.bindings.clone();
        next.insert(target, binding.clone());
        let list: Vec<&Binding> = next.values().collect();
        write_json_atomic(&self.dir, BINDINGS_FILE, &list)
            .map_err(|err| StoreError::Io(err.to_string()))?;
        guard.bindings = next;
        Ok(binding)
    }

    /// # Errors
    /// Returns `StoreError::NotFound` or `StoreError::Io`.
    pub fn delete_binding(&self, target: &str) -> std::result::Result<(), StoreError> {
        let target = target.trim();
        let mut guard = lock_data(&self.data);
        if !guard.bindings.contains_key(target) {
            return Err(StoreError::NotFound("紐付けが見つかりません".into()));
        }
        let mut next = guard.bindings.clone();
        next.remove(target);
        let list: Vec<&Binding> = next.values().collect();
        write_json_atomic(&self.dir, BINDINGS_FILE, &list)
            .map_err(|err| StoreError::Io(err.to_string()))?;
        guard.bindings = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_variables_finds_unique_valid_slots_in_order() {
        assert_eq!(
            extract_variables("{{repo}} の {{branch}} で {{task}} を実行（{{repo}}）"),
            vec!["repo", "branch", "task"],
            "extracts unique placeholders in appearance order"
        );
        assert_eq!(
            extract_variables("no vars {{}} {{bad space}} {{a.b_1-2}} {{unclosed"),
            vec!["a.b_1-2"],
            "ignores empty, malformed, and unclosed slots"
        );
    }

    #[test]
    fn first_run_seeds_practical_defaults_without_effort_medium() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let store = Store::open(data_dir.clone(), dir.path()).unwrap();

        let snippets = store.list_snippets();
        assert!(
            snippets.len() >= 4,
            "seeds practical default snippets: {snippets:?}"
        );
        assert!(
            snippets
                .iter()
                .any(|s| s.title.contains("タスクを全部片付けて")),
            "includes task-work default snippet"
        );
        assert!(
            snippets.iter().any(|s| s.title.contains("差分をレビュー")),
            "includes diff review default snippet"
        );
        assert!(
            snippets
                .iter()
                .any(|s| s.variables.contains(&"repo".into())),
            "default snippets include placeholder variables"
        );

        let presets = store.list_presets();
        assert!(
            presets.len() >= 3,
            "seeds practical default presets: {presets:?}"
        );
        assert!(
            presets.iter().any(|p| p.kind == "agy"),
            "includes agy preset"
        );
        assert!(
            presets.iter().any(|p| p.kind == "codex"),
            "includes codex preset"
        );
        assert!(
            presets.iter().any(|p| p.kind == "claude"),
            "includes claude preset"
        );
        for preset in &presets {
            for arg in &preset.args {
                assert!(
                    !arg.contains("effort:medium") && !arg.contains("--effort"),
                    "preset must not hardcode effort:medium: {preset:?}"
                );
            }
        }
        assert!(
            data_dir.join("snippets.json").exists(),
            "persists snippets.json on first run"
        );
        assert!(
            data_dir.join("presets.json").exists(),
            "persists presets.json on first run"
        );
        assert!(
            store.list_bindings().is_empty(),
            "bindings start empty without error"
        );
    }

    #[test]
    fn deleting_all_items_persists_empty_list_without_reseeding_on_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        {
            let store = Store::open(data_dir.clone(), dir.path()).unwrap();
            for snippet in store.list_snippets() {
                store.delete_snippet(&snippet.id).unwrap();
            }
            for preset in store.list_presets() {
                store.delete_preset(&preset.id).unwrap();
            }
        }
        let reopened = Store::open(data_dir, dir.path()).unwrap();
        assert!(
            reopened.list_snippets().is_empty(),
            "empty snippets.json is respected across restarts"
        );
        assert!(
            reopened.list_presets().is_empty(),
            "empty presets.json is respected across restarts"
        );
    }

    #[test]
    fn snippet_crud_validates_and_persists_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let store = Store::open(data_dir.clone(), dir.path()).unwrap();

        let created = store
            .create_snippet(SnippetInput {
                id: Some("custom-review".into()),
                title: "カスタム確認".into(),
                body: "{{repo}} の {{task}} を確認".into(),
                category: Some("確認".into()),
                order: Some(1),
            })
            .unwrap();
        assert_eq!(created.id, "custom-review", "keeps explicit id");
        assert_eq!(
            created.variables,
            vec!["repo", "task"],
            "extracts variables on create"
        );

        assert!(
            matches!(
                store.create_snippet(SnippetInput {
                    id: Some("custom-review".into()),
                    title: "重複".into(),
                    body: "本文".into(),
                    category: None,
                    order: None,
                }),
                Err(StoreError::Conflict(_))
            ),
            "duplicate id returns conflict"
        );

        let updated = store
            .update_snippet(
                "custom-review",
                SnippetInput {
                    id: None,
                    title: "更新後タイトル".into(),
                    body: "{{branch}} を rebase して".into(),
                    category: Some("Git".into()),
                    order: Some(2),
                },
            )
            .unwrap();
        assert_eq!(
            updated.variables,
            vec!["branch"],
            "recomputes variables on update"
        );

        let reopened = Store::open(data_dir, dir.path()).unwrap();
        let found = reopened
            .list_snippets()
            .into_iter()
            .find(|s| s.id == "custom-review")
            .expect("persisted snippet survives reopen");
        assert_eq!(found.title, "更新後タイトル", "persisted title matches");

        reopened.delete_snippet("custom-review").unwrap();
        assert!(
            matches!(
                reopened.delete_snippet("custom-review"),
                Err(StoreError::NotFound(_))
            ),
            "deleting missing snippet returns not found"
        );
    }

    #[test]
    fn preset_crud_validates_args_and_cwd_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let store = Store::open(data_dir.clone(), dir.path()).unwrap();

        assert!(
            matches!(
                store.create_preset(PresetInput {
                    id: None,
                    name: "Bad CWD".into(),
                    kind: "claude".into(),
                    args: vec![],
                    cwd: Some("relative/path".into()),
                    label: None,
                    order: None,
                }),
                Err(StoreError::Invalid(_))
            ),
            "rejects relative cwd"
        );

        let created = store
            .create_preset(PresetInput {
                id: Some("claude-fast".into()),
                name: "Claude Skip".into(),
                kind: "claude".into(),
                args: vec!["--dangerously-skip-permissions".into()],
                cwd: Some("/tmp".into()),
                label: Some("agent-talkd".into()),
                order: Some(5),
            })
            .unwrap();
        assert_eq!(
            created.args,
            vec!["--dangerously-skip-permissions"],
            "stores extra args"
        );

        let updated = store
            .update_preset(
                "claude-fast",
                PresetInput {
                    id: None,
                    name: "Claude Updated".into(),
                    kind: "claude".into(),
                    args: vec!["--dangerously-skip-permissions".into(), "--verbose".into()],
                    cwd: Some("/var/tmp".into()),
                    label: None,
                    order: Some(3),
                },
            )
            .unwrap();
        assert_eq!(updated.name, "Claude Updated", "updates preset name");
        assert_eq!(updated.label, None, "clears optional label");

        let reopened = Store::open(data_dir, dir.path()).unwrap();
        let loaded = reopened
            .get_preset("claude-fast")
            .expect("preset survives reopen");
        assert_eq!(loaded, updated, "persisted preset matches exactly");

        reopened.delete_preset("claude-fast").unwrap();
        assert!(
            reopened.get_preset("claude-fast").is_none(),
            "deleted preset is removed"
        );
    }

    #[test]
    fn binding_crud_upserts_validates_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let store = Store::open(data_dir.clone(), dir.path()).unwrap();

        assert!(
            matches!(
                store.put_binding("w1:p2", None, None),
                Err(StoreError::Invalid(_))
            ),
            "binding requires at least project or tag"
        );

        let first = store
            .put_binding(
                "agent-talkd",
                Some("sunny-side/agent-talkd".into()),
                Some("agent-talk".into()),
            )
            .unwrap();
        assert_eq!(first.target, "agent-talkd", "target stored");

        let updated = store
            .put_binding("agent-talkd", Some("sunny-side/agent-talkd".into()), None)
            .unwrap();
        assert_eq!(updated.tag, None, "upsert replaces previous fields");

        let reopened = Store::open(data_dir, dir.path()).unwrap();
        assert_eq!(
            reopened.list_bindings(),
            vec![updated],
            "binding survives reopen"
        );

        reopened.delete_binding("agent-talkd").unwrap();
        assert!(
            reopened.list_bindings().is_empty(),
            "deleted binding is removed"
        );
        assert!(
            matches!(
                reopened.delete_binding("agent-talkd"),
                Err(StoreError::NotFound(_))
            ),
            "deleting missing binding returns not found"
        );
    }
}
