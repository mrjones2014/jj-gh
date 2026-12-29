//! End-to-end orchestrator for the `pr` subcommand: loads config, builds the
//! model, then dispatches to the matching handler. The model resolves auth and
//! builds the GitHub client lazily. One module per CLI subcommand; PR lookup
//! helpers live in [`crate::gh::pr_lookup`].

pub(crate) mod auto_merge;
mod create;
mod edit;
pub mod fetch;
mod log;
mod rerun;
mod stack;
mod url;

use crate::{
    cli::{GlobalOpts, GlobalOptsInput},
    commands::pr::url::{PrUrlArgs, PrUrlArgsInput},
    config,
    model::ModelImpl,
};
use anyhow::Result;
use clap::Subcommand;
#[cfg(test)]
use figment::providers::Serialized;
use serde::Serialize;

use self::log::{PrLogArgs, PrLogArgsInput};
use auto_merge::{AutoMergeArgs, AutoMergeArgsInput};
use edit::{EditArgs, EditArgsInput};
use fetch::{FetchArgs, FetchArgsInput};
use rerun::{RerunArgs, RerunArgsInput};
use stack::{StackArgs, StackArgsInput};

pub use create::{CreateArgs, CreateArgsInput};

#[derive(Serialize)]
struct ConfigOverrides<'a, T> {
    #[serde(flatten)]
    global: &'a GlobalOptsInput,
    #[serde(flatten)]
    action: &'a T,
}

#[derive(Debug, Serialize, Subcommand)]
#[serde(untagged)] // NB: `untagged` here is important for config merging
pub enum PrAction {
    /// Enable auto-merge on one or more PRs.
    ///
    /// Accepts PR numbers and/or jj revsets (which may match multiple commits,
    /// e.g. a whole stack via `qv::uw`); revision targets are looked up by
    /// their local bookmarks. When several PRs are targeted, a failure on one
    /// PR does not stop the others; a summary error is reported at the end.
    /// Fails if the repo does not allow auto-merge.
    #[command(visible_alias = "am")]
    AutoMerge(AutoMergeArgsInput),

    /// Open your preferred editor to create a PR from a revision.
    ///
    /// Opens your editor to a markdown file where you can write the PR description,
    /// and set PR metadata like title, labels, auto-merge, etc. via the markdown frontmatter.
    /// This supports stacked PRs; by default the base branch is set to the closest ancestor bookmark
    /// if one exists, otherwise `trunk()`.
    #[command(visible_alias = "c")]
    Create(CreateArgsInput),

    /// Edit an existing PR's title, body, base, labels, reviewers, draft state,
    /// and auto-merge settings via the markdown frontmatter editor flow.
    ///
    /// Resolves the PR from a revision (via its local bookmark) or a PR number,
    /// fetches its current state, and opens your editor. By default, the editor
    /// includes a read-only preview of the PR diff. Applies only metadata you
    /// change: labels you didn't touch keep whatever others (CI bots, etc.) set.
    #[command(visible_alias = "e")]
    Edit(EditArgsInput),

    /// Fetch a pull request into a local bookmark.
    ///
    /// Accepts a PR number. The special `refs/pull/123/head` ref is fetched via
    /// gix because `jj` cannot yet fetch arbitrary refs.
    ///
    /// See: <https://github.com/jj-vcs/jj/issues/4388>
    #[command(visible_alias = "f")]
    Fetch(FetchArgsInput),

    /// Like `jj log`, but injects PR metadata (e.g. number, CI status, URL).
    ///
    /// This works by injecting template aliases keyed by `commit_id` and renders inline PR info
    /// in a temporary config file added via `jj`'s `--config-file` argument. Any arguments after
    /// `--` are forwarded to the underlying `jj log` invocation, e.g. `jj-gh pr log -- -r 'mine()'`.
    /// A default template that mirrors `jj`'s default template is provided, but you may provide
    /// your own with the `-T|--template` argument and use the injected template aliases.
    #[command(visible_alias = "l")]
    Log(PrLogArgsInput),

    /// Re-run CI on one or more PRs.
    ///
    /// Accepts PR numbers and/or jj revsets (which may match multiple
    /// commits, e.g. `qn::ps`); revision targets are looked up via their
    /// local bookmarks. Pass `--all` to target every local PR instead.
    ///
    /// By default, failed jobs are re-run on each PR's completed workflow
    /// runs with a retryable failure; runs still in progress are skipped with
    /// a note, because GitHub refuses to re-run a workflow run until it
    /// reaches the `completed` state. With `--all-jobs`, every completed run
    /// is fully restarted, even successful ones (not to be confused with
    /// `--all`, which targets all local PRs rather than all jobs). With
    /// `--cancel`, in-progress runs that already contain a failed job are
    /// cancelled first and retried once they finalize; combined with
    /// `--all-jobs`, ALL in-progress runs are cancelled and the entire
    /// pipeline is restarted.
    ///
    /// When several PRs are targeted, a failure on one PR does not stop the
    /// others; the command reports a summary error at the end instead.
    ///
    /// With `--watch`, instead of a one-shot retry the selected PRs are
    /// polled continuously and retryable failures are retried as they
    /// happen (optionally capped per run with `--max-retries`), until you
    /// quit. A bare `--watch` implies `--all` and, unlike one-shot `--all`,
    /// also watches currently-green PRs since they can go red later. On a
    /// terminal this shows an inline list with one row per PR (`j`/`k` to
    /// move, `p` to pause retrying the selected PR, `R` to force a
    /// cancel-and-retry of it, `q` to quit); without one it prints plain log
    /// lines per event instead.
    #[command(
        alias = "retry-failed",
        group = clap::ArgGroup::new("retry_target").required(true).multiple(true)
    )]
    Rerun(RerunArgsInput),

    /// Make GitHub match the shape of the local `jj` graph.
    ///
    /// Pushes bookmarks whose remote target has fallen behind, moves each PR's
    /// base branch onto its closest stacked ancestor bookmark, then creates,
    /// reshapes, or dissolves GitHub stacks to match the local chains. The jj
    /// graph is never rewritten: shape it yourself (e.g. via `jj rebase`),
    /// then run this.
    ///
    /// Without arguments it reconciles every local PR, printing the `jj log`
    /// it is working from and the proposed plan before touching anything.
    /// Given revsets or PR numbers it asserts exactly that stack, bottom to
    /// top, which is the escape hatch for when detection gets it wrong. A
    /// revset range like `qv::uw` expands bottom-to-top, so a whole stack can
    /// be asserted with a single argument.
    ///
    /// Without arguments, applying needs a confirmation: answer the prompt, or
    /// pass `--force`. Outside a terminal there is nobody to prompt, so the
    /// plan is printed and `--force` is required to apply it. Naming the PRs
    /// explicitly is itself the confirmation, so that form does not prompt.
    ///
    /// Use `--dry-run` or `--json` to print the plan and stop either way.
    #[command(visible_alias = "s")]
    Stack(StackArgsInput),

    /// Lookup the PR by the given number or revision ID and print its
    /// full URL. This is useful in pipes such as `jj-gh pr url <rev> | pbcopy`
    /// or `jj-gh pr url <rev> | wl-copy`.
    Url(PrUrlArgsInput),
}

/// Dispatch the `pr` subcommand to the matching handler.
///
/// # Errors
///
/// Propagates errors from config loading, lazy auth resolution, jj/GitHub API
/// calls, the editor round-trip, or any sub-handler (`create`, `fetch`,
/// `auto-merge`).
pub async fn dispatch(
    global: GlobalOptsInput,
    repository: Option<String>,
    action: PrAction,
) -> Result<()> {
    let startup = crate::ui::status::push("Resolving workspace");

    let config = config::resolve(
        &ConfigOverrides {
            global: &global,
            action: &action,
        },
        repository.as_deref(),
    )?;
    let globals = GlobalOpts::resolve(global, &config);
    let model = ModelImpl::new(&config, &globals, repository).await?;
    drop(startup);
    match action {
        PrAction::AutoMerge(input) => {
            let args = AutoMergeArgs::resolve(input, &config, &globals);
            auto_merge::run(&model, &args).await?;
        }
        PrAction::Create(input) => {
            let args = CreateArgs::resolve(input, &config, &globals);
            create::run(&model, &args).await?;
        }
        PrAction::Edit(input) => {
            let args = EditArgs::resolve(input, &config, &globals);
            edit::run(&model, &args).await?;
        }
        PrAction::Fetch(input) => {
            let args = FetchArgs::resolve(input, &config, &globals);
            fetch::run(&model, &args).await?;
        }
        PrAction::Log(input) => {
            let args = PrLogArgs::resolve(input, &config, &globals);
            self::log::run(&model, &args).await?;
        }
        PrAction::Rerun(input) => {
            let args = RerunArgs::resolve(input, &config, &globals);
            rerun::run(&model, &args).await?;
        }
        PrAction::Stack(input) => {
            let args = StackArgs::resolve(input, &config, &globals);
            stack::run(&model, &args).await?;
        }
        PrAction::Url(input) => {
            let args = PrUrlArgs::resolve(input, &config, &globals);
            url::run(&model, &args).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AutoMergeMethod, AutoMergeMode, Config};
    use clap::Parser;

    #[derive(clap::Parser, Debug)]
    #[command(no_binary_name = true)]
    struct CreateArgsParser {
        #[command(flatten)]
        args: CreateArgsInput,
    }

    #[derive(clap::Parser, Debug)]
    #[command(no_binary_name = true)]
    struct EditArgsParser {
        #[command(flatten)]
        args: EditArgsInput,
    }

    #[derive(clap::Parser, Debug)]
    #[command(no_binary_name = true)]
    struct PrLogArgsParser {
        #[command(flatten)]
        args: PrLogArgsInput,
    }

    #[derive(clap::Parser, Debug)]
    #[command(no_binary_name = true)]
    struct StackArgsParser {
        #[command(flatten)]
        args: StackArgsInput,
    }

    #[derive(clap::Parser, Debug)]
    #[command(
        no_binary_name = true,
        group = clap::ArgGroup::new("retry_target").required(true).multiple(true)
    )]
    struct RerunArgsParser {
        #[command(flatten)]
        args: RerunArgsInput,
    }

    #[derive(clap::Parser, Debug)]
    #[command(no_binary_name = true)]
    struct AutoMergeArgsParser {
        #[command(flatten)]
        args: AutoMergeArgsInput,
    }

    /// Parses [`PrAction`] itself so subcommand names and aliases can be
    /// asserted (the flattened mirror parsers above cannot see them).
    #[derive(clap::Parser, Debug)]
    #[command(no_binary_name = true)]
    struct PrActionParser {
        #[command(subcommand)]
        action: PrAction,
    }

    fn parse_create(argv: &[&str]) -> CreateArgsInput {
        CreateArgsParser::try_parse_from(argv.iter().copied())
            .expect("CreateArgsInput failed to parse")
            .args
    }

    fn parse_edit(argv: &[&str]) -> EditArgsInput {
        EditArgsParser::try_parse_from(argv.iter().copied())
            .expect("EditArgsInput failed to parse")
            .args
    }

    fn parse_pr_log(argv: &[&str]) -> PrLogArgsInput {
        PrLogArgsParser::try_parse_from(argv.iter().copied())
            .expect("PrLogArgsInput failed to parse")
            .args
    }

    #[test]
    fn action_serializes_as_flat_config_overlay() {
        let action = PrAction::Create(parse_create(&["@-", "--draft"]));
        let value = serde_json::to_value(action).unwrap();

        assert_eq!(value.get("draft"), Some(&serde_json::Value::Bool(true)));
        assert!(value.get("Create").is_none());
        assert!(value.get("create").is_none());
    }

    #[test]
    fn create_allow_private_flag_parses() {
        assert!(parse_create(&["@-", "--allow-private"]).allow_private);
        assert!(!parse_create(&["@-"]).allow_private);
    }

    #[test]
    fn auto_merge_accepts_multiple_targets_in_order() {
        let parsed = AutoMergeArgsParser::try_parse_from(["42", "qv::uw"])
            .expect("multiple positional targets should parse")
            .args;
        assert_eq!(parsed.revsets, vec!["42", "qv::uw"]);
    }

    #[test]
    fn auto_merge_requires_a_target() {
        AutoMergeArgsParser::try_parse_from::<[&str; 0], _>([])
            .expect_err("bare auto-merge should be rejected");
    }

    #[test]
    fn auto_merge_stack_flag_accepts_target_on_either_side() {
        for argv in [&["42", "--stack"][..], &["--stack", "42"][..]] {
            let parsed = AutoMergeArgsParser::try_parse_from(argv.iter().copied())
                .expect("stack mode should accept the positional target on either side")
                .args;
            assert_eq!(parsed.revsets, vec!["42"]);
            assert!(parsed.stack);
            assert!(!parsed.cancel);
        }
    }

    #[test]
    fn auto_merge_cancel_flag_accepts_target_on_either_side() {
        for argv in [&["42", "--cancel"][..], &["--cancel", "42"][..]] {
            let parsed = AutoMergeArgsParser::try_parse_from(argv.iter().copied())
                .expect("cancel mode should accept the positional target on either side")
                .args;
            assert_eq!(parsed.revsets, vec!["42"]);
            assert!(parsed.cancel);
            assert!(!parsed.stack);
        }
    }

    #[test]
    fn auto_merge_stack_and_cancel_conflict() {
        AutoMergeArgsParser::try_parse_from(["42", "--stack", "--cancel"])
            .expect_err("--stack and --cancel should be mutually exclusive");
    }

    #[test]
    fn rerun_requires_target_or_all() {
        RerunArgsParser::try_parse_from::<[&str; 0], _>([])
            .expect_err("bare rerun should be rejected");
    }

    #[test]
    fn rerun_all_conflicts_with_targets() {
        RerunArgsParser::try_parse_from(["--all", "42"])
            .expect_err("--all with a PR should be rejected");
    }

    #[test]
    fn rerun_all_allows_cancel() {
        let parsed = RerunArgsParser::try_parse_from(["--all", "--cancel"])
            .expect("--all --cancel should parse")
            .args;
        assert!(parsed.all);
        assert!(parsed.cancel);
        assert_eq!(parsed.revsets, [] as [String; 0]);
    }

    #[test]
    fn rerun_accepts_multiple_targets_in_order() {
        let parsed = RerunArgsParser::try_parse_from(["42", "qn::ps", "abc"])
            .expect("multiple positional targets should parse")
            .args;
        assert_eq!(parsed.revsets, vec!["42", "qn::ps", "abc"]);
    }

    #[test]
    fn rerun_all_jobs_parses_alone_and_with_cancel() {
        let parsed = RerunArgsParser::try_parse_from(["42", "--all-jobs"])
            .expect("--all-jobs should parse")
            .args;
        assert!(parsed.all_jobs);
        assert!(!parsed.cancel);

        let parsed = RerunArgsParser::try_parse_from(["42", "--all-jobs", "--cancel"])
            .expect("--all-jobs --cancel should parse")
            .args;
        assert!(parsed.all_jobs);
        assert!(parsed.cancel);
    }

    #[test]
    fn rerun_cancel_timeout_requires_cancel() {
        RerunArgsParser::try_parse_from(["42", "--cancel-timeout", "10"])
            .expect_err("--cancel-timeout without --cancel should be rejected");
    }

    #[test]
    fn rerun_watch_parses_alone_and_with_targets() {
        let parsed = RerunArgsParser::try_parse_from(["--watch"])
            .expect("bare --watch should satisfy the target group")
            .args;
        assert!(parsed.watch);
        assert!(!parsed.all);
        assert_eq!(parsed.revsets, [] as [String; 0]);

        let parsed = RerunArgsParser::try_parse_from(["--watch", "42", "mine()"])
            .expect("--watch with targets should parse")
            .args;
        assert!(parsed.watch);
        assert_eq!(parsed.revsets, vec!["42", "mine()"]);

        let parsed = RerunArgsParser::try_parse_from(["--watch", "--all"])
            .expect("--watch --all is redundant but allowed")
            .args;
        assert!(parsed.watch);
        assert!(parsed.all);
    }

    #[test]
    fn rerun_all_conflicts_with_positional_targets() {
        RerunArgsParser::try_parse_from(["--all", "42"])
            .expect_err("--all with positional targets should be rejected");
    }

    #[test]
    fn rerun_watch_flags_require_watch() {
        RerunArgsParser::try_parse_from(["42", "--poll-interval", "30"])
            .expect_err("--poll-interval without --watch should be rejected");
        RerunArgsParser::try_parse_from(["42", "--max-retries", "3"])
            .expect_err("--max-retries without --watch should be rejected");
        RerunArgsParser::try_parse_from(["--watch", "--poll-interval", "0"])
            .expect_err("a zero poll interval should be rejected");

        let parsed = RerunArgsParser::try_parse_from([
            "--watch",
            "--poll-interval",
            "30",
            "--max-retries",
            "3",
        ])
        .expect("watch flags should parse with --watch")
        .args;
        assert_eq!(parsed.poll_interval, 30);
        assert_eq!(parsed.max_retries, Some(3));
    }

    #[test]
    fn rerun_subcommand_and_hidden_alias_both_parse() {
        let parsed = PrActionParser::try_parse_from(["rerun", "42"])
            .expect("`rerun` should be the primary subcommand name");
        assert!(matches!(parsed.action, PrAction::Rerun(_)));

        let parsed = PrActionParser::try_parse_from(["retry-failed", "42"])
            .expect("`retry-failed` should remain a hidden alias");
        assert!(matches!(parsed.action, PrAction::Rerun(_)));
    }

    fn merged_create(argv: &[&str], toml_config: &str) -> Config {
        let argv = parse_create(argv);
        let fig = config::defaults_figment()
            .merge(config::JjConfProvider::from_memory("test", toml_config))
            .merge(Serialized::defaults(&argv));
        config::extract(&fig).unwrap()
    }

    fn merged_edit(argv: &[&str], toml_config: &str) -> Config {
        let argv = parse_edit(argv);
        let fig = config::defaults_figment()
            .merge(config::JjConfProvider::from_memory("test", toml_config))
            .merge(Serialized::defaults(&argv));
        config::extract(&fig).unwrap()
    }

    fn merged_stack(argv: &[&str], toml_config: &str) -> Config {
        let argv = StackArgsParser::try_parse_from(argv.iter().copied())
            .expect("StackArgsInput failed to parse")
            .args;
        let fig = config::defaults_figment()
            .merge(config::JjConfProvider::from_memory("test", toml_config))
            .merge(Serialized::defaults(&argv));
        config::extract(&fig).unwrap()
    }

    fn merged_pr_log(argv: &[&str], toml_config: &str) -> Config {
        let argv = parse_pr_log(argv);
        let fig = config::defaults_figment()
            .merge(config::JjConfProvider::from_memory("test", toml_config))
            .merge(Serialized::defaults(&argv));
        config::extract(&fig).unwrap()
    }

    #[test]
    fn create_bare_argv_lets_config_win() {
        let c = merged_create(
            &["@-"],
            r#"
            [jj-gh]
            draft = true
            auto_merge = true
            auto_merge_method = "squash"
            pr_create_show_diffs = false
            "#,
        );
        assert!(c.draft);
        assert_eq!(c.auto_merge, AutoMergeMode::Infer);
        assert_eq!(c.auto_merge_method, AutoMergeMethod::Squash);
        assert!(!c.pr_create_show_diffs);

        let c = merged_create(
            &["@-"],
            r#"
            [jj-gh]
            draft = false
            auto_merge = false
            auto_merge_method = "rebase"
            pr_create_show_diffs = true
            "#,
        );
        assert!(!c.draft);
        assert_eq!(c.auto_merge, AutoMergeMode::False);
        assert_eq!(c.auto_merge_method, AutoMergeMethod::Rebase);
        assert!(c.pr_create_show_diffs);
    }

    #[test]
    fn create_positive_flags_override_config() {
        let c = merged_create(
            &[
                "@-",
                "--draft",
                "--auto-merge",
                "--diffs",
                "--auto-merge-method",
                "rebase",
            ],
            r#"
            [jj-gh]
            draft = false
            auto_merge = false
            auto_merge_method = "merge"
            pr_create_show_diffs = false
            "#,
        );
        assert!(c.draft);
        assert_eq!(c.auto_merge, AutoMergeMode::Infer);
        assert_eq!(c.auto_merge_method, AutoMergeMethod::Rebase);
        assert!(c.pr_create_show_diffs);
    }

    #[test]
    fn create_auto_merge_value_requires_equals() {
        assert_eq!(
            parse_create(&["@-", "--auto-merge"]).auto_merge,
            Some(AutoMergeMode::Infer)
        );
        for (value, expected) in [
            ("false", AutoMergeMode::False),
            ("infer", AutoMergeMode::Infer),
            ("all", AutoMergeMode::All),
            ("below", AutoMergeMode::Below),
        ] {
            let flag = format!("--auto-merge={value}");
            assert_eq!(
                parse_create(&["@-", &flag]).auto_merge,
                Some(expected),
                "flag: {flag}"
            );
        }
    }

    #[test]
    fn create_auto_merge_space_value_is_rejected() {
        let err = CreateArgsParser::try_parse_from(["@-", "--auto-merge", "all"])
            .expect_err("a separate value should be rejected");
        assert!(err.to_string().contains("--auto-merge=all"), "err: {err}");
    }

    #[test]
    fn create_title_template_cli_overrides_config() {
        let c = merged_create(
            &["@-", "--title-template", "description.first_line()"],
            r#"
            [jj-gh]
            pr_create_title_template = "description"
            "#,
        );
        assert_eq!(c.pr_create_title_template, "description.first_line()");
    }

    #[test]
    fn create_negative_flags_override_config() {
        let c = merged_create(
            &["@-", "--no-draft", "--no-auto-merge", "--no-diffs"],
            "\
            [jj-gh]\n\
            draft = true\n\
            auto_merge = true\n\
            pr_create_show_diffs = true\n\
            ",
        );
        assert!(!c.draft);
        assert_eq!(c.auto_merge, AutoMergeMode::False);
        assert!(!c.pr_create_show_diffs);
    }

    #[test]
    fn create_auto_stack_defaults_on() {
        let c = merged_create(&["@-"], "");
        assert!(c.auto_stack);
    }

    #[test]
    fn create_auto_stack_config_wins_over_bare_argv() {
        let c = merged_create(
            &["@-"],
            "\
            [jj-gh]\n\
            auto_stack = false\n\
            ",
        );
        assert!(!c.auto_stack);
    }

    #[test]
    fn create_stack_flags_override_config() {
        let c = merged_create(
            &["@-", "--stack"],
            "\
            [jj-gh]\n\
            auto_stack = false\n\
            ",
        );
        assert!(c.auto_stack);

        let c = merged_create(
            &["@-", "--no-stack"],
            "\
            [jj-gh]\n\
            auto_stack = true\n\
            ",
        );
        assert!(!c.auto_stack);
    }

    #[test]
    fn pr_stack_auto_push_defaults_on() {
        let c = merged_stack(&[], "");
        assert!(c.auto_push);
    }

    #[test]
    fn pr_stack_auto_push_config_wins_over_bare_argv() {
        let c = merged_stack(
            &[],
            "\
            [jj-gh]\n\
            auto_push = false\n\
            ",
        );
        assert!(!c.auto_push);
    }

    #[test]
    fn pr_stack_push_flags_override_config() {
        let c = merged_stack(
            &["--push"],
            "\
            [jj-gh]\n\
            auto_push = false\n\
            ",
        );
        assert!(c.auto_push);

        let c = merged_stack(
            &["--no-push"],
            "\
            [jj-gh]\n\
            auto_push = true\n\
            ",
        );
        assert!(!c.auto_push);
    }

    #[test]
    fn edit_bare_argv_lets_diff_config_win() {
        let c = merged_edit(
            &["42"],
            "\
            [jj-gh]\n\
            pr_edit_show_diffs = false\n\
            ",
        );
        assert!(!c.pr_edit_show_diffs);
    }

    #[test]
    fn edit_diff_flags_override_config() {
        let c = merged_edit(
            &["42", "--diffs"],
            "\
            [jj-gh]\n\
            pr_edit_show_diffs = false\n\
            ",
        );
        assert!(c.pr_edit_show_diffs);

        let c = merged_edit(
            &["42", "--no-diffs"],
            "\
            [jj-gh]\n\
            pr_edit_show_diffs = true\n\
            ",
        );
        assert!(!c.pr_edit_show_diffs);
    }

    #[test]
    fn create_equals_value_syntax_is_rejected() {
        let err =
            CreateArgsParser::try_parse_from(["@-", "--draft=true"]).expect_err("should reject");
        assert!(
            err.to_string().contains("unexpected value"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn pr_log_bare_argv_lets_config_nerdfonts_win() {
        let c = merged_pr_log(
            &[],
            "\n\
            [jj-gh]\n\
            nerdfonts = true\n\
            ",
        );
        assert!(c.nerdfonts);

        let c = merged_pr_log(
            &[],
            "\n\
            [jj-gh]\n\
            nerdfonts = false\n\
            ",
        );
        assert!(!c.nerdfonts);
    }

    #[test]
    fn pr_log_nerdfonts_flags_override_config() {
        let c = merged_pr_log(
            &["--nerdfonts"],
            "\n\
            [jj-gh]\n\
            nerdfonts = false\n\
            ",
        );
        assert!(c.nerdfonts);

        let c = merged_pr_log(
            &["--no-nerdfonts"],
            "\n\
            [jj-gh]\n\
            nerdfonts = true\n\
            ",
        );
        assert!(!c.nerdfonts);
    }

    #[test]
    fn pr_stack_bare_argv_lets_config_nerdfonts_win() {
        let c = merged_stack(
            &[],
            "\n\
            [jj-gh]\n\
            nerdfonts = true\n\
            ",
        );
        assert!(c.nerdfonts);

        let c = merged_stack(
            &[],
            "\n\
            [jj-gh]\n\
            nerdfonts = false\n\
            ",
        );
        assert!(!c.nerdfonts);
    }

    #[test]
    fn pr_stack_nerdfonts_flags_override_config() {
        let c = merged_stack(
            &["--nerdfonts"],
            "\n\
            [jj-gh]\n\
            nerdfonts = false\n\
            ",
        );
        assert!(c.nerdfonts);

        let c = merged_stack(
            &["--no-nerdfonts"],
            "\n\
            [jj-gh]\n\
            nerdfonts = true\n\
            ",
        );
        assert!(!c.nerdfonts);
    }

    #[test]
    fn fetch_cli_template_overrides_config() {
        let input = FetchArgsInput {
            pr: 1,
            template: Some("cli-{number}".into()),
            force: false,
        };
        let fig = config::defaults_figment()
            .merge(Serialized::default(
                "pr_fetch_bookmark_template",
                "cfg-{number}",
            ))
            .merge(Serialized::defaults(&input));
        let c = config::extract(&fig).unwrap();
        assert_eq!(
            c.pr_fetch_bookmark_template.as_deref(),
            Some("cli-{number}")
        );
    }

    #[test]
    fn auto_merge_args_keep_cli_and_config_methods_separate() {
        let input = AutoMergeArgsInput {
            revsets: vec!["1".into()],
            stack: false,
            cancel: false,
            auto_merge_method: Some(AutoMergeMethod::Squash),
        };
        let fig = config::defaults_figment()
            .merge(Serialized::default(
                "auto_merge_method",
                AutoMergeMethod::Rebase,
            ))
            .merge(Serialized::defaults(&input));
        let config = config::extract(&fig).unwrap();
        assert_eq!(config.auto_merge_method, AutoMergeMethod::Rebase);

        let resolved = AutoMergeArgs::resolve(input, &config, &resolve_globals(&[]));
        assert_eq!(resolved.auto_merge_method, Some(AutoMergeMethod::Squash));
        assert_eq!(
            resolved.configured_auto_merge_method,
            AutoMergeMethod::Rebase
        );
    }

    /// Build the resolved [`GlobalOpts`] from CLI args plus a config layer that
    /// sets both remote keys. Shared by the two precedence tests below.
    fn resolve_globals(cli: &[&str]) -> crate::cli::GlobalOpts {
        use crate::cli::{GlobalOpts, GlobalOptsInput};
        use clap::Parser;

        #[derive(clap::Parser, Debug)]
        #[command(no_binary_name = true)]
        struct GlobalParser {
            #[command(flatten)]
            opts: GlobalOptsInput,
        }

        let global = GlobalParser::try_parse_from(cli).unwrap().opts;
        let fig = config::defaults_figment()
            .merge(config::JjConfProvider::from_memory(
                "test",
                r#"
                [jj-gh]
                default_remote = "cfg-origin"
                upstream_remote = "cfg-upstream"
                "#,
            ))
            .merge(Serialized::defaults(&global));
        let c = config::extract(&fig).unwrap();
        GlobalOpts::resolve(global, &c)
    }

    #[test]
    fn global_remote_flag_outranks_config_fallback() {
        // The CLI flag is the `.cli` override; the config value is the
        // fallback. They sit at opposite ends of the precedence chain, so the
        // flag no longer merges into the config key.
        let globals = resolve_globals(&["--remote", "fork", "--upstream-remote", "canonical"]);
        assert_eq!(globals.remote.cli().map(String::as_str), Some("fork"));
        assert_eq!(
            globals.remote.fallback().map(String::as_str),
            Some("cfg-origin")
        );
        assert_eq!(
            globals.remote.or_fallback().map(String::as_str),
            Some("fork")
        );
        assert_eq!(
            globals.upstream_remote.or_fallback().map(String::as_str),
            Some("canonical")
        );
    }

    #[test]
    fn config_remote_used_when_global_not_set() {
        let globals = resolve_globals(&[]);
        assert_eq!(globals.remote.cli(), None);
        assert_eq!(
            globals.remote.or_fallback().map(String::as_str),
            Some("cfg-origin")
        );
        assert_eq!(
            globals.upstream_remote.or_fallback().map(String::as_str),
            Some("cfg-upstream")
        );
    }
}
