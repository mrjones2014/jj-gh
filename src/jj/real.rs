//! `jj` CLI-backed [`Jj`] implementation.
//!
//! Remote-URL reads go through `gix` against the git store
//! reported by `jj git root` (which resolves secondary jj workspaces to
//! the primary workspace's store). The repository is discovered once at
//! [`JjCli::new`] and reused for every subsequent gix operation.

use crate::jj::{CommitInfo, Jj, PushedBookmark, jj_argv};
use anyhow::{Context, Result, anyhow};
use gix::bstr::ByteSlice;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Build a jj template that emits a JSON object: each `(key, expr)` becomes
/// `"key": json(expr)`.
fn json_object_template(fields: &[(&str, &str)]) -> String {
    let body = fields
        .iter()
        .map(|(name, expr)| format!(r#""\"{name}\":" ++ json({expr})"#))
        .collect::<Vec<_>>()
        .join(r#" ++ "," ++ "#);
    format!(r#""{{" ++ {body} ++ "}}""#)
}

/// Production [`Jj`] impl that shells out to the system `jj` binary.
///
/// Caches a `gix::Repository` discovered at construction so all gix-backed
/// reads share one handle.
pub struct JjCli {
    repo: Rc<gix::Repository>,
    repository: Option<String>,
}

impl JjCli {
    /// Resolve the git store via `jj git root` and open it with gix.
    /// Subsequent gix operations reuse the cached [`gix::Repository`].
    /// Every `jj` invocation gets `repository` as its `--repository`.
    ///
    /// # Errors
    ///
    /// Propagates failures from `jj git root` or git store discovery.
    pub async fn new(repository: Option<String>) -> Result<Self> {
        let repo = open_git_store(repository.as_deref()).await?;
        Ok(Self::from_repository(Rc::new(repo), repository))
    }

    pub(crate) fn from_repository(repo: Rc<gix::Repository>, repository: Option<String>) -> Self {
        Self { repo, repository }
    }

    async fn run_jj(&self, args: &[&str]) -> Result<Vec<u8>> {
        run_jj(self.repository(), args).await
    }

    async fn run_jj_strs(&self, args: &[String]) -> Result<Vec<u8>> {
        let refs = args.iter().map(String::as_str).collect::<Vec<&str>>();
        self.run_jj(&refs).await
    }

    async fn run_jj_passthrough(&self, args: &[&str]) -> Result<()> {
        log_jj_command(self.repository(), args);
        crate::proc::stream(&jj_argv(self.repository(), args)).await
    }
}

impl Jj for JjCli {
    fn repository(&self) -> Option<&str> {
        self.repository.as_deref()
    }

    fn default_remote(&self) -> Result<Option<String>> {
        Ok(self
            .repo
            .find_default_remote(gix::remote::Direction::Push)
            .transpose()
            .context("resolving default remote for repository")?
            .and_then(|remote| remote.name().map(|remote| remote.as_ref().to_string())))
    }

    fn remote_names(&self) -> Result<Vec<String>> {
        Ok(self
            .repo
            .remote_names()
            .into_iter()
            .map(|name| name.to_str_lossy().into_owned())
            .collect())
    }

    async fn resolve_rev(&self, rev: &str) -> Result<CommitInfo> {
        let _status = crate::ui::status::push("Resolving revision");
        let template = json_object_template(&[
            ("change_id", "change_id"),
            ("commit_id", "commit_id"),
            ("description", "description"),
            ("bookmarks", "bookmarks.map(|b| b.name())"),
        ]);
        let stdout = self
            .run_jj(&[
                "log",
                "--no-graph",
                "-r",
                rev,
                "--limit",
                "1",
                "-T",
                &template,
            ])
            .await?;
        serde_json::from_slice(&stdout)
            .with_context(|| format!("could not parse jj log output for `{rev}`"))
    }

    async fn resolve_revset(&self, revset: &str) -> Result<Vec<CommitInfo>> {
        let _status = crate::ui::status::push("Resolving revisions");
        let record = json_object_template(&[
            ("change_id", "change_id"),
            ("commit_id", "commit_id"),
            ("description", "description"),
            ("bookmarks", "bookmarks.map(|b| b.name())"),
        ]);
        let template = format!(r#"{record} ++ "\n""#);
        let stdout = self
            .run_jj(&["log", "--no-graph", "-r", revset, "-T", &template])
            .await?;
        std::str::from_utf8(&stdout)
            .context("jj log output is not UTF-8")?
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                serde_json::from_str(l).with_context(|| format!("parsing commit record `{l}`"))
            })
            .collect()
    }

    async fn stacked_ancestor_bookmark(&self, rev: &str) -> Result<Option<String>> {
        let _status = crate::ui::status::push("Finding stacked ancestor");
        // Ignore bookmarks that are already in trunk. They cannot be the base
        // of an active PR stack.
        let revset = format!("heads(ancestors(({rev})-) & bookmarks() & ~::trunk())");
        let stdout = self
            .run_jj(&[
                "log",
                "--no-graph",
                "-r",
                &revset,
                "--limit",
                "1",
                "-T",
                "json(bookmarks.map(|b| b.name()))",
            ])
            .await?;
        if stdout.is_empty() {
            return Ok(None);
        }
        let bookmarks = serde_json::from_slice::<Vec<String>>(&stdout)
            .context("could not parse jj bookmarks output")?;
        Ok(bookmarks.into_iter().next())
    }

    async fn first_commit_description(&self, revset: &str) -> Result<String> {
        let _status = crate::ui::status::push("Reading commit description");
        let stdout = self
            .run_jj(&[
                "log",
                "--no-graph",
                "--reversed",
                "-r",
                revset,
                "--limit",
                "1",
                "-T",
                "description.first_line()",
            ])
            .await?;
        Ok(std::str::from_utf8(&stdout)
            .context("jj log output is not UTF-8")?
            .trim()
            .to_string())
    }

    fn remote_url(&self, name: &str) -> Result<Option<String>> {
        let remote = self.repo.find_remote(name).ok();
        Ok(remote.and_then(|remote| {
            remote
                .url(gix::remote::Direction::Fetch)
                .map(ToString::to_string)
        }))
    }

    async fn push(
        &self,
        rev: &str,
        bookmark: Option<&str>,
        remote: String,
        allow_private: bool,
    ) -> Result<()> {
        let argv = push_argv(rev, bookmark, &remote, allow_private);
        let refs = argv.iter().map(String::as_str).collect::<Vec<&str>>();
        self.run_jj_passthrough(&refs)
            .await
            .context("pushing revision")
    }

    async fn push_bookmarks(
        &self,
        bookmarks: &[String],
        remote: String,
        allow_private: bool,
    ) -> Result<()> {
        let mut argv = vec![
            "git".into(),
            "push".into(),
            "--remote".into(),
            remote.clone(),
        ];
        for b in bookmarks {
            argv.extend(["-b".into(), b.into()]);
        }
        if allow_private {
            argv.push("--allow-private".into());
        }
        let refs = argv.iter().map(String::as_str).collect::<Vec<&str>>();
        self.run_jj_passthrough(&refs)
            .await
            .with_context(|| format!("pushing {} bookmark(s) to `{remote}`", bookmarks.len()))
    }

    async fn private_commits_revset(&self) -> Result<Option<String>> {
        let _status = crate::ui::status::push("Reading jj config");
        let Ok(stdout) = self.run_jj(&["config", "get", "git.private-commits"]).await else {
            return Ok(None);
        };
        let revset = std::str::from_utf8(&stdout)
            .context("jj config get output is not UTF-8")?
            .trim()
            .to_string();
        Ok((!revset.is_empty()).then_some(revset))
    }

    async fn trunk_branch(&self) -> Result<Option<String>> {
        let _status = crate::ui::status::push("Finding trunk branch");
        let stdout = self
            .run_jj(&[
                "log",
                "--no-graph",
                "-r",
                "trunk()",
                "--limit",
                "1",
                "-T",
                "json(bookmarks.map(|b| b.name()))",
            ])
            .await?;
        if stdout.is_empty() {
            return Ok(None);
        }
        let names = serde_json::from_slice::<Vec<String>>(&stdout)
            .context("could not parse jj bookmarks output")?;
        Ok(names.into_iter().next())
    }

    async fn remote_bookmark_sha(&self, bookmark: &str, remote: &str) -> Result<Option<String>> {
        let _status = crate::ui::status::push(format!("Checking remote bookmark {bookmark}"));
        let revset = format!("remote_bookmarks(exact:{bookmark:?}, remote=exact:{remote:?})");
        let stdout = self
            .run_jj(&[
                "log",
                "--no-graph",
                "-r",
                &revset,
                "--limit",
                "1",
                "-T",
                "commit_id",
            ])
            .await?;
        let sha = std::str::from_utf8(&stdout)
            .context("jj log output is not UTF-8")?
            .trim()
            .to_string();
        Ok(Some(sha).filter(|s| !s.is_empty()))
    }

    async fn git_import(&self) -> Result<()> {
        self.run_jj_passthrough(&["git", "import"])
            .await
            .context("importing Git state")
    }

    async fn eval_template(
        &self,
        revset: &str,
        template: &str,
        config_file: Option<&Path>,
        reversed: bool,
        color: bool,
    ) -> Result<String> {
        let _status = crate::ui::status::push("Rendering template");
        let args = eval_template_argv(revset, template, config_file, reversed, color);
        String::from_utf8(self.run_jj_strs(&args).await?).context("jj log output is not UTF-8")
    }

    async fn diff(&self, revset: &str) -> Result<String> {
        let _status = crate::ui::status::push("Rendering diff");
        let stdout = self
            .run_jj(&["diff", "--git", "-r", revset, "--color=never"])
            .await?;
        String::from_utf8(stdout).context("jj diff output is not UTF-8")
    }

    async fn pr_diff(&self, base_oid: &str, head_oid: &str) -> Result<String> {
        let _status = crate::ui::status::push("Rendering diff");
        let stdout = self.run_jj_strs(&pr_diff_argv(base_oid, head_oid)).await?;
        String::from_utf8(stdout).context("jj diff output is not UTF-8")
    }

    async fn pushed_bookmarks(&self, remote: &str) -> Result<Vec<PushedBookmark>> {
        let _status = crate::ui::status::push("Reading pushed bookmarks");
        // `jj bookmark list --tracked --remote <remote>` emits one entry per
        // local/remote side of each tracked bookmark; filtering on
        // `if(remote, ...)` keeps only the local-side row, whose
        // `normal_target.commit_id()` is the local commit (which may diverge
        // from the remote target, e.g. local rebase without push).
        //
        // Emit NDJSON: one `PushedBookmark` per line, parsed via serde so
        // bookmark names with unusual characters round-trip safely.
        let record = json_object_template(&[
            ("name", "name"),
            ("local_commit_id", "normal_target.commit_id()"),
        ]);
        // Skip the remote-side row, and skip local rows whose normal_target
        // is missing (e.g. the remote bookmark was deleted); calling
        // `commit_id()` on an absent target leaks jj's
        // `<Error: No Commit available>` literal into the JSON stream.
        let template = format!(r#"if(remote, "", if(normal_target, {record} ++ "\n", ""))"#);
        let stdout = self
            .run_jj(&[
                "bookmark",
                "list",
                "--tracked",
                "--remote",
                remote,
                "-T",
                &template,
            ])
            .await?;
        let mut bookmarks = std::str::from_utf8(&stdout)
            .context("jj bookmark list output is not UTF-8")?
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                serde_json::from_str(l).with_context(|| format!("parsing bookmark record `{l}`"))
            })
            .collect::<Result<Vec<PushedBookmark>>>()?;
        bookmarks.sort_by(|a, b| a.name.cmp(&b.name));
        bookmarks.dedup_by(|a, b| a.name == b.name);
        Ok(bookmarks)
    }
}

/// Open the workspace's git store, located via `jj git root` so colocated
/// and non-colocated workflows both work.
pub(crate) async fn open_git_store(repository: Option<&str>) -> Result<gix::Repository> {
    let git_root = git_root(repository).await?;
    gix::open(&git_root).with_context(|| format!("opening git store at `{}`", git_root.display()))
}

/// Absolute path of the repository's git store, via `jj git root`. Run from
/// a secondary workspace, this reports the primary workspace's store, so
/// callers need no workspace resolution of their own.
async fn git_root(repository: Option<&str>) -> Result<PathBuf> {
    let stdout = run_jj(repository, &["git", "root"]).await?;
    let path = std::str::from_utf8(&stdout)
        .context("jj git root output is not UTF-8")?
        .trim()
        .to_string();
    if path.is_empty() {
        return Err(anyhow!("jj git root returned an empty path"));
    }
    Ok(PathBuf::from(path))
}

async fn run_jj(repository: Option<&str>, args: &[&str]) -> Result<Vec<u8>> {
    log_jj_command(repository, args);
    crate::proc::capture(&jj_argv(repository, args)).await
}

fn log_jj_command(repository: Option<&str>, args: &[&str]) {
    log::debug!("running {}", shell_words::join(jj_argv(repository, args)));
}

/// Build the argv passed to `run_jj` for [`Jj::eval_template`]. Pure so it
/// can be unit tested without spawning.
fn eval_template_argv(
    revset: &str,
    template: &str,
    config_file: Option<&Path>,
    reversed: bool,
    color: bool,
) -> Vec<String> {
    let mut argv = Vec::<String>::with_capacity(10);
    if let Some(path) = config_file {
        argv.push("--config-file".into());
        argv.push(path.to_string_lossy().into_owned());
    }
    argv.push("log".into());
    argv.push("-r".into());
    argv.push(revset.into());
    argv.push("--no-graph".into());
    argv.push(format!(
        "--color={}",
        if color { "always" } else { "never" }
    ));
    if reversed {
        argv.push("--reversed".into());
    }
    argv.push("-T".into());
    argv.push(template.into());
    argv
}

/// Build the argv passed to `run_jj_passthrough` for [`Jj::push`]. Pure so it
/// can be unit tested without spawning.
fn push_argv(rev: &str, bookmark: Option<&str>, remote: &str, allow_private: bool) -> Vec<String> {
    let mut argv = ["git", "push", "--remote", remote]
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    match bookmark {
        Some(b) => argv.extend(["-b".into(), b.into()]),
        None => argv.extend(["-c".into(), rev.into()]),
    }
    if allow_private {
        argv.push("--allow-private".into());
    }
    argv
}

/// Build a three-dot-style diff from the best common ancestor to the PR head.
fn pr_diff_argv(base_oid: &str, head_oid: &str) -> Vec<String> {
    vec![
        "diff".into(),
        "--git".into(),
        "--from".into(),
        format!("heads(::({base_oid}) & ::({head_oid}))"),
        "--to".into(),
        head_oid.into(),
        "--color=never".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_bookmarks_argv(bookmarks: &[String], remote: &str, allow_private: bool) -> Vec<String> {
        let mut argv = vec![
            "git".into(),
            "push".into(),
            "--remote".into(),
            remote.into(),
        ];
        for b in bookmarks {
            argv.extend(["-b".into(), b.into()]);
        }
        if allow_private {
            argv.push("--allow-private".into());
        }
        argv
    }

    #[test]
    fn eval_template_argv_minimal() {
        let argv = eval_template_argv("@", "description", None, false, false);
        assert_eq!(
            argv,
            vec![
                "log",
                "-r",
                "@",
                "--no-graph",
                "--color=never",
                "-T",
                "description"
            ]
        );
    }

    #[test]
    fn eval_template_argv_with_config_file_and_reversed() {
        let argv = eval_template_argv(
            "trunk()..@",
            "description.first_line()",
            Some(Path::new("/tmp/x.toml")),
            true,
            false,
        );
        assert_eq!(
            argv,
            vec![
                "--config-file",
                "/tmp/x.toml",
                "log",
                "-r",
                "trunk()..@",
                "--no-graph",
                "--color=never",
                "--reversed",
                "-T",
                "description.first_line()",
            ]
        );
    }

    #[test]
    fn eval_template_argv_config_file_precedes_subcommand() {
        let argv = eval_template_argv("@", "x", Some(Path::new("/c.toml")), false, false);
        let log_idx = argv.iter().position(|s| s == "log").unwrap();
        let cfg_idx = argv.iter().position(|s| s == "--config-file").unwrap();
        assert!(cfg_idx < log_idx, "--config-file must precede `log`");
    }

    #[test]
    fn push_argv_bookmark() {
        assert_eq!(
            push_argv("@-", Some("feature"), "origin", false),
            vec!["git", "push", "--remote", "origin", "-b", "feature"]
        );
    }

    #[test]
    fn push_argv_change_with_allow_private() {
        assert_eq!(
            push_argv("@-", None, "origin", true),
            vec![
                "git",
                "push",
                "--remote",
                "origin",
                "-c",
                "@-",
                "--allow-private"
            ]
        );
    }

    #[test]
    fn pr_diff_argv_uses_merge_base_and_remote_head_oid() {
        assert_eq!(
            pr_diff_argv("base", "head"),
            vec![
                "diff",
                "--git",
                "--from",
                "heads(::(base) & ::(head))",
                "--to",
                "head",
                "--color=never",
            ]
        );
    }

    #[test]
    fn push_bookmarks_argv_single() {
        assert_eq!(
            push_bookmarks_argv(&["feature".into()], "origin", false),
            vec!["git", "push", "--remote", "origin", "-b", "feature"]
        );
    }

    #[test]
    fn push_bookmarks_argv_multiple() {
        assert_eq!(
            push_bookmarks_argv(
                &["feat-a".into(), "feat-b".into(), "feat-c".into()],
                "origin",
                false
            ),
            vec![
                "git", "push", "--remote", "origin", "-b", "feat-a", "-b", "feat-b", "-b", "feat-c"
            ]
        );
    }

    #[test]
    fn push_bookmarks_argv_with_allow_private() {
        assert_eq!(
            push_bookmarks_argv(&["feature".into()], "origin", true),
            vec![
                "git",
                "push",
                "--remote",
                "origin",
                "-b",
                "feature",
                "--allow-private"
            ]
        );
    }
}
