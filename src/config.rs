//! Layered config resolution.
//!
//! Values come from (low to high priority):
//! 1. Built-in defaults via [`Config::default`].
//! 2. jj's own `ui.editor` (`jj config list ui.editor`), mapped to `editor`.
//!    jj resolves `$JJ_EDITOR`/`$VISUAL`/`$EDITOR` into this value itself.
//! 3. jj user config (`jj config list --user jj-gh`).
//! 4. jj repo config (`jj config list --repo jj-gh`).
//! 5. jj workspace config (`jj config list --workspace jj-gh`).
//! 6. File pointed to by `$JJ_GH_EXTRA_CONFIG`.
//! 7. Env overlay (`JJ_GH_TEMPLATE`, `JJ_GH_TEMPLATE_FILE`).
//!
//! Token sources (`--gh-askpass`, `$GH_ASKPASS`, `$JJ_GH_TOKEN`, `$GH_TOKEN`,
//! `gh_token`) are resolved outside this figment stack, in [`crate::auth`].
//!
//! We ask jj for the merged `jj-gh` subtree per scope via
//! `jj config list --<level> jj-gh` rather than reading config files
//! ourselves. This tracks whatever layering jj applies (XDG dirs, `conf.d`
//! include dirs, `--config` overrides, extensions) instead of reimplementing
//! its discovery rules. Each scope's dotted-key TOML output feeds
//! [`JjConfProvider`].
//!
//! `pr_create_template` / `pr_create_template_file` are also exposed via
//! per-layer extraction ([`user_layer_template`], [`repo_layer_template`]) so
//! body resolution can prefer a repo-local `.github/PULL_REQUEST_TEMPLATE.md`
//! over a globally-configured jj template.

use anyhow::Result;
use figment::{
    Figment, Metadata, Profile, Provider,
    providers::Serialized,
    value::{Dict, Map},
};
use jj_gh_config_derive::config_schema;
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const UI_EDITOR_KEY: &str = "ui.editor";

config_schema! {
    /// Askpass helper command that prints a GitHub token on stdout. Lowest of
    /// the askpass sources: `--gh-askpass` and `$GH_ASKPASS` outrank it.
    gh_askpass: Option<crate::util::ShellCommand> = None,

    /// Timeout in seconds for the askpass helper.
    askpass_timeout_secs: u64 = 20,

    /// GitHub auth token. Never logged. Resolved via askpass when absent.
    /// `SecretString` does not impl `Serialize` (intentional; we never emit
    /// it back to figment), so the serde skip is per-field rather than via
    /// the macro's default `skip_serializing_if = "Option::is_none"`.
    #[serde(skip_serializing)]
    #[schemars(with = "Option<String>")]
    gh_token: Option<SecretString> = None,

    /// Fallback base branch when neither `--base` nor an ancestor bookmark
    /// nor jj `trunk()` resolves. If none of the above resolve, and this
    /// option is not set, an error will occur.
    default_base_branch: Option<String> = None,

    /// Fallback git remote for the user's own pushes and PR head lookups.
    /// Used only when the repository's default remote cannot be auto-resolved;
    /// the `--remote` flag and git's own default-remote detection both take
    /// precedence over this.
    default_remote: Option<String> = None,

    /// Git remote used as the PR target in fork workflows. When unset,
    /// commands that need a target fall back to
    /// [`crate::gh::remote::DEFAULT_UPSTREAM_REMOTE`].
    upstream_remote: Option<String> = None,

    /// Path to a markdown template file used as the PR body.
    #[env("JJ_GH_TEMPLATE_FILE", path)]
    pr_create_template_file: Option<PathBuf> = None,

    /// jj template string used to render the PR body.
    #[env("JJ_GH_TEMPLATE", string)]
    pr_create_template: Option<String> = None,

    /// jj template string used to render candidate PR titles.
    pr_create_title_template: String = "description.first_line()".into(),

    /// Which commit to use for the default PR title: `base` (oldest) or `head` (newest).
    default_title_source: DefaultTitleSource = DefaultTitleSource::Base,

    /// Open new PRs as drafts.
    draft: bool = false,

    /// Auto-merge scope for newly created PRs: `false`, `infer`, `all`, or
    /// `below`. `infer` means the whole GitHub stack when the PR is stacked
    /// and a single-PR request otherwise. The legacy boolean `true` is an
    /// alias for `infer`.
    auto_merge: AutoMergeMode = AutoMergeMode::False,

    /// Merge method used when auto-merge is enabled.
    auto_merge_method: AutoMergeMethod = AutoMergeMethod::Merge,

    /// Link stacked PRs into a GitHub stack automatically.
    auto_stack: bool = true,

    /// Editor command for the PR editor flow. When unset, falls back to jj's
    /// `ui.editor` (which jj itself resolves from `$JJ_EDITOR`, `$VISUAL`, and
    /// `$EDITOR`).
    editor: Option<crate::util::ShellCommand> = None,

    /// Show a preview of the PR diffs while creating PR body.
    pr_create_show_diffs: bool = true,

    /// Show a preview of the PR diffs while editing a PR.
    pr_edit_show_diffs: bool = true,

    /// jj template used to render the bookmark name in `pr fetch`.
    pr_fetch_bookmark_template: Option<String> = None,

    /// jj template used by `pr log`.
    pr_log_template: Option<String> = None,

    /// Push bookmarks whose remote target has fallen behind before `pr stack`
    /// links them into a GitHub stack.
    auto_push: bool = true,

    /// Render Nerd-Fonts glyphs in TUI output.
    nerdfonts: bool = true,
}

/// GitHub merge method used when enabling auto-merge on a PR.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    clap::ValueEnum,
    schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
#[clap(rename_all = "lowercase")]
pub enum AutoMergeMethod {
    #[default]
    Merge,
    Squash,
    Rebase,
}

/// Scope of an auto-merge request, shared by config and the PR editor.
///
/// `infer` follows the GitHub stack: whole-stack for a stacked PR, single-PR
/// otherwise. `all` always requests whole-stack coverage (falling back to a
/// single PR when there is no stack), `below` requests coverage through this
/// PR and eligible PRs beneath it, and `false` cancels any covering request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
#[clap(rename_all = "lowercase")]
pub enum AutoMergeMode {
    #[default]
    False,
    Infer,
    All,
    Below,
}

impl AutoMergeMode {
    /// All accepted editor/config spellings.
    pub const KEYWORDS: &'static [&'static str] = &["false", "infer", "all", "below"];

    /// Lowercase config/editor spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::False => "false",
            Self::Infer => "infer",
            Self::All => "all",
            Self::Below => "below",
        }
    }

    /// Parse one of the documented keywords. Boolean `true` is *not* accepted
    /// here; it is handled by [`serde::Deserialize`] as a deprecated alias.
    #[must_use]
    pub fn from_keyword(value: &str) -> Option<Self> {
        match value {
            "false" => Some(Self::False),
            "infer" => Some(Self::Infer),
            "all" => Some(Self::All),
            "below" => Some(Self::Below),
            _ => None,
        }
    }
}

impl std::fmt::Display for AutoMergeMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl serde::Serialize for AutoMergeMode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for AutoMergeMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ModeVisitor;

        impl serde::de::Visitor<'_> for ModeVisitor {
            type Value = AutoMergeMode;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("`false`, `infer`, `all`, `below`, or the legacy boolean `true`")
            }

            fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<Self::Value, E> {
                if value {
                    log::info!(
                        "`auto_merge = true` is deprecated; use `auto_merge = \"infer\"` instead"
                    );
                    Ok(AutoMergeMode::Infer)
                } else {
                    Ok(AutoMergeMode::False)
                }
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                AutoMergeMode::from_keyword(value)
                    .ok_or_else(|| E::unknown_variant(value, AutoMergeMode::KEYWORDS))
            }
        }

        deserializer.deserialize_any(ModeVisitor)
    }
}

impl schemars::JsonSchema for AutoMergeMode {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AutoMergeMode".into()
    }

    fn json_schema(_gen: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "Scope of an auto-merge request, shared by config and the PR editor.\n\n`infer` follows the GitHub stack: whole-stack for a stacked PR, single-PR\notherwise. `all` always requests whole-stack coverage (falling back to a\nsingle PR when there is no stack), `below` requests coverage through this\nPR and eligible PRs beneath it, and `false` cancels any covering request.",
            "anyOf": [
                {
                    "type": "string",
                    "enum": ["false", "infer", "all", "below"]
                },
                {
                    "type": "boolean"
                }
            ]
        })
    }
}

/// Which commit to use for the default PR title.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    clap::ValueEnum,
    schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
#[clap(rename_all = "lowercase")]
pub enum DefaultTitleSource {
    /// Use the oldest commit in the PR (closest to the base branch).
    #[default]
    Base,
    /// Use the newest commit in the PR (the head/top of the stack).
    Head,
}

/// Build the layered figment without extracting. Callers (e.g. CLI dispatch)
/// can stack additional providers (like `Serialized::defaults(&args)`) before
/// calling [`extract`].
#[must_use]
pub fn load_figment(repository: Option<&str>) -> Figment {
    // A single unscoped `jj config list jj-gh` returns the fully merged
    // subtree (user < repo < workspace, plus conf.d and `--config`), so the
    // main config path needs just one jj subprocess. The scoped queries below
    // exist only for the per-layer template split.
    let mut fig = defaults_figment()
        .merge(jj_ui_editor_provider(repository))
        .merge(jj_config_provider(repository, None));
    if let Some(p) = std::env::var_os("JJ_GH_EXTRA_CONFIG") {
        fig = fig.merge(JjConfProvider::from_file(PathBuf::from(p)));
    }
    fig.merge(Serialized::defaults(env_overlay()))
}

/// A [`Figment`] preloaded with the built-in defaults. Compose [`JjConfProvider`]s
/// onto this for hermetic tests, then hand to [`extract`].
#[must_use]
pub fn defaults_figment() -> Figment {
    Figment::from(Serialized::defaults(Config::default()))
}

/// PR-body template values resolved against a single jj config layer (or a
/// bucket of layers). Used by [`user_layer_template`] and
/// [`repo_layer_template`] so body resolution can prefer a per-repo
/// `.github/PULL_REQUEST_TEMPLATE.md` over a globally-set jj template while
/// still honoring repo-local jj-template overrides.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LayerTemplate {
    pub pr_create_template: Option<String>,
    pub pr_create_template_file: Option<PathBuf>,
}

/// Extract the PR-body template values defined at the user-level jj config
/// only (`jj config path --user`). Values set in repo or workspace configs are
/// ignored.
///
/// # Errors
///
/// Returns an error if a layer's TOML cannot be parsed.
pub fn user_layer_template(repository: Option<&str>) -> Result<LayerTemplate> {
    extract_layer_template(vec![jj_config_provider(repository, Some("--user"))])
}

/// Extract the PR-body template values defined in repo, workspace, or
/// `JJ_GH_EXTRA_CONFIG` layers. Values set in the user-level config are
/// ignored.
///
/// # Errors
///
/// Returns an error if a layer's TOML cannot be parsed.
pub fn repo_layer_template(repository: Option<&str>) -> Result<LayerTemplate> {
    let mut providers = vec![
        jj_config_provider(repository, Some("--repo")),
        jj_config_provider(repository, Some("--workspace")),
    ];
    if let Some(p) = std::env::var_os("JJ_GH_EXTRA_CONFIG") {
        providers.push(JjConfProvider::from_file(PathBuf::from(p)));
    }
    extract_layer_template(providers)
}

fn extract_layer_template(providers: Vec<JjConfProvider>) -> Result<LayerTemplate> {
    let mut fig = Figment::from(Serialized::defaults(LayerTemplate::default()));
    for provider in providers {
        fig = fig.merge(provider);
    }
    fig.extract::<LayerTemplate>().map_err(Into::into)
}

/// Extract a [`Config`] from a fully composed [`Figment`].
///
/// # Errors
///
/// Returns an error if serde extraction fails.
pub fn extract(fig: &Figment) -> Result<Config> {
    fig.extract().map_err(Into::into)
}

/// Resolve config from all persistent/env layers plus serialized CLI
/// overrides.
///
/// # Errors
///
/// Returns an error if a config layer cannot be read or the merged config
/// cannot be extracted.
pub fn resolve(overrides: &impl Serialize, repository: Option<&str>) -> Result<Config> {
    let fig = load_figment(repository).merge(Serialized::defaults(overrides));
    extract(&fig)
}

/// Query jj for the `jj-gh` subtree at a single scope (`None` = merged across
/// all scopes). Returns a provider that contributes nothing when the command
/// fails or the scope is unavailable (e.g. `--repo` outside any repo).
fn jj_config_provider(repository: Option<&str>, scope: Option<&str>) -> JjConfProvider {
    let mut argv = crate::jj::jj_command(repository);
    argv.extend(["config", "list"]);
    argv.extend(scope);
    argv.push("jj-gh");
    let out = crate::proc::capture_sync(&argv);
    JjConfProvider::from_jj(scope_label(scope), stdout_to_string(out))
}

fn scope_label(scope: Option<&str>) -> String {
    match scope {
        Some(s) => format!("jj config list {s} jj-gh"),
        None => "jj config list jj-gh".into(),
    }
}

fn stdout_to_string(out: Option<Vec<u8>>) -> Option<String> {
    out.and_then(|bytes| String::from_utf8(bytes).ok())
}

/// Query jj for its own editor setting. jj resolves `$JJ_EDITOR` (above the
/// config value) and `$VISUAL`/`$EDITOR` (below it) into `ui.editor` itself,
/// so the captured value already carries jj's full editor precedence.
fn jj_ui_editor_provider(repository: Option<&str>) -> UiEditorProvider {
    let mut argv = crate::jj::jj_command(repository);
    argv.extend(["config", "list", UI_EDITOR_KEY]);
    let out = crate::proc::capture_sync(&argv);
    UiEditorProvider {
        contents: stdout_to_string(out),
    }
}

/// Figment provider mapping jj's `ui.editor` onto the jj-gh `editor` key.
/// Merged below the jj-gh config layers in [`load_figment`], so an explicit
/// jj-gh `editor` (and the `--editor` flag above it) still wins. Contributes
/// nothing when the jj command fails, the key is unset, or the value is
/// malformed.
struct UiEditorProvider {
    /// Captured `jj config list ui.editor` stdout (dotted-key TOML). `None`
    /// when the command failed or the key is unset.
    contents: Option<String>,
}

impl Provider for UiEditorProvider {
    fn metadata(&self) -> Metadata {
        Metadata::named("jj config (ui.editor)").source(format!("<jj config list {UI_EDITOR_KEY}>"))
    }

    fn data(&self) -> Result<Map<Profile, Dict>, figment::Error> {
        let Some(argv) = self.contents.as_deref().and_then(ui_editor_argv) else {
            return Ok(Map::new());
        };
        let mut table = toml::Table::new();
        table.insert(
            "editor".into(),
            toml::Value::Array(argv.into_iter().map(toml::Value::String).collect()),
        );
        Serialized::defaults(table).data()
    }
}

/// Parse `jj config list ui.editor` output into an editor argv. Handles the
/// three shapes jj accepts for `ui.editor`: a string (shell-split), an array
/// of strings, and the structured `{ command = ..., env = ... }` form (the
/// `env` map is ignored with a warning). Malformed values are logged and
/// skipped so a broken `ui.editor` never aborts jj-gh.
fn ui_editor_argv(contents: &str) -> Option<Vec<String>> {
    let parsed = toml::from_str::<toml::Value>(contents)
        .inspect_err(|e| log::warn!("ignoring jj {UI_EDITOR_KEY}: unparseable TOML: {e}"))
        .ok()?;
    let value = parsed.get("ui").and_then(|ui| ui.get("editor"))?;
    ui_editor_value_argv(value)
}

fn ui_editor_value_argv(value: &toml::Value) -> Option<Vec<String>> {
    match value {
        toml::Value::String(raw) => match shell_words::split(raw) {
            Ok(parts) if !parts.is_empty() => Some(parts),
            Ok(_) => None,
            Err(e) => {
                log::warn!("ignoring jj {UI_EDITOR_KEY}: could not shell-split: {e}");
                None
            }
        },
        toml::Value::Array(items) => {
            let parts = items
                .iter()
                .map(|item| item.as_str().map(ToString::to_string))
                .collect::<Option<Vec<String>>>();
            match parts {
                Some(parts) if !parts.is_empty() => Some(parts),
                Some(_) => None,
                None => {
                    log::warn!("ignoring jj {UI_EDITOR_KEY}: array must contain only strings");
                    None
                }
            }
        }
        toml::Value::Table(table) => {
            if table.contains_key("env") {
                log::warn!("jj {UI_EDITOR_KEY} `env` map is not supported by jj-gh; ignoring it");
            }
            table.get("command").and_then(ui_editor_value_argv)
        }
        _ => {
            log::warn!("ignoring jj {UI_EDITOR_KEY}: expected a string, array, or command table");
            None
        }
    }
}

/// Source for a [`JjToolsProvider`].
enum TomlSource {
    /// Read from a file on disk. Missing files contribute no values.
    File(PathBuf),
    /// Pre-captured `jj config list` stdout (dotted-key TOML) for one scope.
    /// `contents` is `None` when the command failed or the scope was
    /// unavailable, in which case the source contributes no values.
    Jj {
        label: String,
        contents: Option<String>,
    },
    /// In-memory TOML, labelled by source name. Test-only.
    #[cfg(test)]
    Memory { name: String, contents: String },
    /// Simulated "file is missing"; contributes no values. Test-only.
    #[cfg(test)]
    Absent { name: String },
}

/// Figment provider that extracts the `jj-gh` subtree from a TOML source.
pub struct JjConfProvider {
    source: TomlSource,
}

impl JjConfProvider {
    #[must_use]
    pub fn from_file(path: impl Into<PathBuf>) -> Self {
        Self {
            source: TomlSource::File(path.into()),
        }
    }

    #[must_use]
    fn from_jj(label: String, contents: Option<String>) -> Self {
        Self {
            source: TomlSource::Jj { label, contents },
        }
    }

    #[cfg(test)]
    pub(crate) fn from_memory(name: impl Into<String>, contents: impl Into<String>) -> Self {
        Self {
            source: TomlSource::Memory {
                name: name.into(),
                contents: contents.into(),
            },
        }
    }

    #[cfg(test)]
    fn from_absent(name: impl Into<String>) -> Self {
        Self {
            source: TomlSource::Absent { name: name.into() },
        }
    }

    fn read(&self) -> Result<Option<String>, SourceError> {
        match &self.source {
            TomlSource::File(path) => match std::fs::read_to_string(path) {
                Ok(s) => Ok(Some(s)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(SourceError::Io(e.to_string())),
            },
            TomlSource::Jj { contents, .. } => Ok(contents.clone()),
            #[cfg(test)]
            TomlSource::Memory { contents, .. } => Ok(Some(contents.clone())),
            #[cfg(test)]
            TomlSource::Absent { .. } => Ok(None),
        }
    }

    fn source_label(&self) -> String {
        match &self.source {
            TomlSource::File(path) => path.display().to_string(),
            TomlSource::Jj { label, .. } => format!("<{label}>"),
            #[cfg(test)]
            TomlSource::Memory { name, .. } => format!("<memory:{name}>"),
            #[cfg(test)]
            TomlSource::Absent { name } => format!("<absent:{name}>"),
        }
    }
}

impl Provider for JjConfProvider {
    fn metadata(&self) -> Metadata {
        Metadata::named("jj config (jj-gh)").source(self.source_label())
    }

    fn data(&self) -> Result<Map<Profile, Dict>, figment::Error> {
        let contents = self
            .read()
            .map_err(|e| figment::Error::from(e.to_string()))?;
        let Some(contents) = contents else {
            return Ok(Map::new());
        };
        let table =
            extract_jj_gh_subtree(&contents).map_err(|e| figment::Error::from(e.to_string()))?;
        let Some(table) = table else {
            return Ok(Map::new());
        };
        for &(key, message) in __DEPRECATED_CONFIG_KEYS {
            if table.contains_key(key) {
                log::warn!("{message} Source: {}.", self.source_label());
            }
        }
        Serialized::defaults(table).data()
    }
}

#[derive(Debug, thiserror::Error)]
enum SourceError {
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Toml(String),
    #[error("`jj-gh` must be a TOML table")]
    NotATable,
}

fn extract_jj_gh_subtree(contents: &str) -> Result<Option<toml::Table>, SourceError> {
    let parsed =
        toml::from_str::<toml::Value>(contents).map_err(|e| SourceError::Toml(e.to_string()))?;
    let Some(subtree) = parsed.get("jj-gh") else {
        return Ok(None);
    };
    let table = subtree.as_table().ok_or(SourceError::NotATable)?.clone();
    Ok(Some(table))
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::ExposeSecret;

    fn from_layers<I: IntoIterator<Item = JjConfProvider>>(layers: I) -> Result<Config> {
        let mut fig = defaults_figment();
        for layer in layers {
            fig = fig.merge(layer);
        }
        extract(&fig)
    }

    #[test]
    fn defaults_when_no_layers() {
        let config = from_layers([]).unwrap();
        assert_eq!(config.askpass_timeout_secs, 20);
        assert_eq!(config.default_base_branch, None);
        assert!(!config.draft);
        assert!(config.gh_token.is_none());
    }

    #[test]
    fn no_deprecated_config_keys() {
        assert!(
            __DEPRECATED_CONFIG_KEYS.is_empty(),
            "no config keys are currently deprecated"
        );
    }

    #[test]
    fn absent_source_is_non_fatal() {
        let config = from_layers([JjConfProvider::from_absent("global")]).unwrap();
        assert_eq!(config.default_base_branch, None);
    }

    #[test]
    fn later_layers_override_earlier_layers() {
        let config = from_layers([
            JjConfProvider::from_memory(
                "lo",
                r#"
                [jj-gh]
                default_base_branch = "develop"
                askpass_timeout_secs = 5
                "#,
            ),
            JjConfProvider::from_memory(
                "hi",
                r#"
                [jj-gh]
                default_base_branch = "trunk"
                "#,
            ),
        ])
        .unwrap();
        assert_eq!(config.default_base_branch.as_deref(), Some("trunk"));
        assert_eq!(config.askpass_timeout_secs, 5);
    }

    #[test]
    fn token_deserializes_as_redacted_secret() {
        let config = from_layers([JjConfProvider::from_memory(
            "with-token",
            r#"
            [jj-gh]
            gh_token = "ghp_super_secret"
            "#,
        )])
        .unwrap();
        let token = config.gh_token.as_ref().expect("gh_token field present");
        assert_eq!(token.expose_secret(), "ghp_super_secret");

        let debug_output = format!("{config:?}");
        assert!(
            !debug_output.contains("ghp_super_secret"),
            "Debug output leaked token: {debug_output}"
        );
    }

    #[test]
    fn ignores_unrelated_jj_config_keys() {
        let config = from_layers([JjConfProvider::from_memory(
            "noise",
            r#"
            [user]
            name = "user"
            email = "user@example.com"

            [jj-gh]
            default_base_branch = "main"
            "#,
        )])
        .unwrap();
        assert_eq!(config.default_base_branch.as_deref(), Some("main"));
    }

    #[test]
    fn rejects_non_table_subtree() {
        let err = from_layers([JjConfProvider::from_memory(
            "bad",
            r#"
            "jj-gh" = "not a table"
            "#,
        )])
        .unwrap_err();
        assert!(err.to_string().contains("must be a TOML table"));
    }

    #[test]
    fn extract_returns_none_when_subtree_absent() {
        let parsed = extract_jj_gh_subtree("[other]\nkey = 1\n").unwrap();
        assert!(parsed.is_none());
    }

    #[test]
    fn extract_returns_table_when_present() {
        let parsed = extract_jj_gh_subtree(
            r#"
            [jj-gh]
            default_base_branch = "trunk"
            "#,
        )
        .unwrap();
        let table = parsed.expect("subtree present");
        assert_eq!(
            table.get("default_base_branch").and_then(|v| v.as_str()),
            Some("trunk")
        );
    }

    #[test]
    fn pr_fetch_bookmark_template_round_trips() {
        let config = from_layers([JjConfProvider::from_memory(
            "tmpl",
            r#"
            [jj-gh]
            pr_fetch_bookmark_template = '"pr-" ++ pr_number'
            "#,
        )])
        .unwrap();
        assert_eq!(
            config.pr_fetch_bookmark_template.as_deref(),
            Some(r#""pr-" ++ pr_number"#)
        );
    }

    fn ui_editor(contents: &str) -> UiEditorProvider {
        UiEditorProvider {
            contents: Some(contents.to_string()),
        }
    }

    #[test]
    fn ui_editor_string_is_shell_split() {
        assert_eq!(
            ui_editor_argv(r#"ui.editor = "nvim +7""#),
            Some(vec!["nvim".to_string(), "+7".to_string()])
        );
    }

    #[test]
    fn ui_editor_array_passes_through() {
        assert_eq!(
            ui_editor_argv(r#"ui.editor = ["code", "--wait"]"#),
            Some(vec!["code".to_string(), "--wait".to_string()])
        );
    }

    #[test]
    fn ui_editor_structured_uses_command() {
        assert_eq!(
            ui_editor_argv(r#"ui.editor = { command = ["emacsclient", "-t"], env = { K = "v" } }"#),
            Some(vec!["emacsclient".to_string(), "-t".to_string()])
        );
    }

    #[test]
    fn ui_editor_malformed_values_are_skipped() {
        assert_eq!(ui_editor_argv(""), None);
        assert_eq!(ui_editor_argv("not toml at all ==="), None);
        assert_eq!(ui_editor_argv(r#"ui.editor = """#), None);
        assert_eq!(ui_editor_argv(r#"ui.editor = "nvim '""#), None);
        assert_eq!(ui_editor_argv("ui.editor = []"), None);
        assert_eq!(ui_editor_argv("ui.editor = [1, 2]"), None);
        assert_eq!(ui_editor_argv("ui.editor = 42"), None);
        assert_eq!(ui_editor_argv(r#"other.key = "x""#), None);
    }

    #[test]
    fn ui_editor_fills_editor_when_jj_gh_editor_unset() {
        let fig = defaults_figment().merge(ui_editor(r#"ui.editor = "nvim""#));
        let config = extract(&fig).unwrap();
        assert_eq!(
            config.editor,
            Some(crate::util::ShellCommand(vec!["nvim".to_string()]))
        );
    }

    #[test]
    fn jj_gh_editor_outranks_ui_editor() {
        let fig = defaults_figment()
            .merge(ui_editor(r#"ui.editor = "nvim""#))
            .merge(JjConfProvider::from_memory(
                "cfg",
                r#"
                [jj-gh]
                editor = ["code", "--wait"]
                "#,
            ));
        let config = extract(&fig).unwrap();
        assert_eq!(
            config.editor,
            Some(crate::util::ShellCommand(vec![
                "code".to_string(),
                "--wait".to_string()
            ]))
        );
    }

    #[test]
    fn absent_ui_editor_contributes_nothing() {
        let fig = defaults_figment().merge(UiEditorProvider { contents: None });
        let config = extract(&fig).unwrap();
        assert_eq!(config.editor, None);
    }

    #[test]
    fn pr_create_template_fields_round_trip() {
        let config = from_layers([JjConfProvider::from_memory(
            "tmpl",
            r#"
            [jj-gh]
            pr_create_template = "description.first_line()"
            pr_create_template_file = "/repo/.github/PULL_REQUEST_TEMPLATE.md"
            pr_create_title_template = "description.first_line().upper()"
            "#,
        )])
        .unwrap();
        assert_eq!(
            config.pr_create_template.as_deref(),
            Some("description.first_line()")
        );
        assert_eq!(
            config.pr_create_template_file.as_deref(),
            Some(std::path::Path::new(
                "/repo/.github/PULL_REQUEST_TEMPLATE.md"
            ))
        );
        assert_eq!(
            config.pr_create_title_template,
            "description.first_line().upper()"
        );
    }
}
