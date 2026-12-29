use crate::{
    cli::GlobalOpts,
    commands::pr::auto_merge::{AutoMergeTarget, CreatedAutoMerge},
    config::{self, AutoMergeMethod, AutoMergeMode, DefaultTitleSource},
    editor::{self, ApplyChangesCtx},
    frontmatter::Frontmatter,
    fs::RealFs,
    gh::{CreatePrRequest, Gh, PrDetails, remote, stack_detect},
    jj::{
        self, Jj,
        inject::{TemplateAliases, quote_jj},
    },
    logging,
    model::Model,
    template::{self, TemplateSource},
    ui::{PrLinks, Stream},
};
use anyhow::{Context, Result, anyhow, bail};
use jj_gh_config_derive::subcommand_args;
use std::collections::HashMap;
use std::path::PathBuf;

mod title_picker;

/// A PR this run produced: freshly created, or the already-open one found for
/// the revision. The URL rides along so the summary can hyperlink it.
struct CreatedPr {
    number: u64,
    html_url: String,
    /// Bookmark name for the PR's head branch (always set for created PRs;
    /// `None` for already-open PRs where we didn't create the branch).
    bookmark: Option<String>,
    /// Auto-merge intent from the editor frontmatter, applied only after stack
    /// linking. `None` for an already-open PR, which create never modifies.
    auto_merge: Option<CreatedAutoMerge>,
}

/// jj template rendering one `<change id> <description first line>` row per
/// commit, for the private-commit bail message.
const PRIVATE_LISTING_TEMPLATE: &str =
    r#"change_id.short() ++ " " ++ description.first_line() ++ "\n""#;

subcommand_args! {
    pub struct CreateArgs {
        /// Revision(s) to create PR(s) from. Pass multiple revisions to create a stack.
        #[arg(value_name = "REV", required = true, value_parser = reject_reserved_rev)]
        pub revs: Vec<String>,

        /// Override the base bookmark. Default: closest ancestor bookmark on
        /// the stack, falling back to jj `trunk()`, then to the configured
        /// `default_base_branch`. Errors if none resolve.
        #[arg(long, value_name = "BRANCH")]
        #[config(fallback = "default_base_branch")]
        pub base: Option<String>,

        /// Force the PR to be a draft. Overrides config (default: `draft = false`).
        /// Use `--no-draft` to force non-draft.
        #[arg(
            long,
            num_args = 0,
            default_missing_value = "true",
            default_value_if("no_draft", "true", Some("false"))
        )]
        #[config]
        pub draft: bool,

        /// Force the PR to be non-draft. Overrides config.
        #[arg(long, conflicts_with = "draft")]
        pub no_draft: bool,

        /// Enable auto-merge on the PR after creation. Bare flag means
        /// `infer`: the whole GitHub stack when stacked, otherwise this PR.
        /// Overrides config (default: `auto_merge = false`). Explicit values
        /// require `=` (`--auto-merge=all`, `=below`, `=infer`, `=false`).
        #[arg(
            long,
            num_args = 0..=1,
            require_equals = true,
            value_enum,
            default_missing_value = "infer",
            default_value_if("no_auto_merge", "true", Some("false"))
        )]
        #[config]
        pub auto_merge: AutoMergeMode,

        /// Disable auto-merge on the created PR. Overrides config.
        #[arg(long, conflicts_with = "auto_merge")]
        pub no_auto_merge: bool,

        /// Merge method used when auto-merge is enabled. Overrides config
        /// `auto_merge_method` (default `merge`).
        #[arg(long, value_name = "METHOD", value_enum)]
        #[config]
        pub auto_merge_method: AutoMergeMethod,

        /// jj template string used to render the PR body. Evaluated against the
        /// revset being PR'd in chronological order (`--reversed`), so a
        /// multi-commit stack renders bottom-up.
        ///
        /// Mutually exclusive with `--template-file` and `--no-template`.
        ///
        /// All standard jj template builtins are available (`description`,
        /// `commit_id`, `author`, etc.). The following template aliases are also
        /// injected:
        ///
        /// - `pr_title`: default title (first-line description of the oldest or newest commit, depending on `default_title_source`).
        ///
        /// - `pr_base`: resolved base branch; owner-qualified (`owner:branch`) for cross-fork PRs.
        ///
        /// - `pr_head_branch`: existing local bookmark on the rev, or empty if the rev is unpushed.
        ///
        /// - `pr_oldest_rev_id`: 40-char hex commit SHA of the oldest commit in the revset.
        #[arg(short = 'T', long, value_name = "TEMPLATE", conflicts_with_all = ["template_file", "no_template"])]
        pub template: Option<String>,

        /// Path or name (under `.github/PULL_REQUEST_TEMPLATE/`) of a markdown
        /// template file to use as the PR body. Mutually exclusive with `-T` and
        /// `--no-template`.
        #[arg(long, value_name = "PATH_OR_NAME", conflicts_with_all = ["template", "no_template"])]
        pub template_file: Option<String>,

        /// Skip body templating entirely.
        #[arg(long, conflicts_with_all = ["template", "template_file"])]
        pub no_template: bool,

        /// Interactively choose which commit supplies the PR title.
        #[arg(long)]
        pub pick_title: bool,

        /// jj template string used to render candidate PR titles. Evaluated
        /// once per commit in the PR revset.
        #[arg(long, value_name = "TEMPLATE")]
        #[config(maps_to = "pr_create_title_template")]
        pub title_template: String,

        /// Which commit's description to use as the default PR title.
        /// `base` uses the oldest commit (default), `head` uses the newest.
        /// Overrides config `default_title_source`.
        #[arg(long = "title-source", value_name = "SOURCE", value_enum)]
        #[config]
        pub default_title_source: crate::config::DefaultTitleSource,

        /// Editor command, e.g. `--editor "nvim +7"`. Precedence: this flag,
        /// then `editor` in config, then jj's `ui.editor` (which jj itself
        /// resolves from `$JJ_EDITOR`, `$VISUAL`, and `$EDITOR`).
        #[arg(short = 'e', long, value_name = "CMD", value_parser = crate::util::parse_shell_command)]
        #[config]
        pub editor: Option<crate::util::ShellCommand>,

        /// Create the PR without opening an editor. Useful when combined with
        /// `--draft`.
        #[arg(long)]
        pub no_edit: bool,

        /// Show a preview of the PR diffs while creating the PR body.
        /// Overrides `pr_create_show_diffs` configuration. Use `--no-diffs` to disable.
        #[arg(
            long = "diffs",
            num_args = 0,
            default_missing_value = "true",
            default_value_if("no_diffs", "true", Some("false"))
        )]
        #[config(maps_to = "pr_create_show_diffs")]
        pub show_diffs: bool,

        /// Hide the PR diff preview while creating the PR body. Overrides config.
        #[arg(long = "no-diffs", conflicts_with = "show_diffs")]
        pub no_diffs: bool,

        /// Automatically link created PRs into a GitHub stack when stacked.
        /// Default: true. Use `--no-stack` to disable.
        #[arg(
            long = "stack",
            num_args = 0,
            default_missing_value = "true",
            default_value_if("no_stack", "true", Some("false"))
        )]
        #[config]
        pub auto_stack: bool,

        /// Disable automatic stack linking. Overrides config.
        #[arg(long = "no-stack", conflicts_with = "auto_stack")]
        pub no_stack: bool,

        /// Push bookmarks of detected stack members before creating PRs.
        /// Default: true. Use `--no-push` to disable.
        #[arg(
            long = "push",
            num_args = 0,
            default_missing_value = "true",
            default_value_if("no_push", "true", Some("false"))
        )]
        #[config]
        pub auto_push: bool,

        /// Do not push bookmarks of existing stack members. Overrides config.
        #[arg(long = "no-push", conflicts_with = "auto_push")]
        pub no_push: bool,

        /// Skip the private-commit check and pass `--allow-private` to
        /// `jj git push`, pushing commits that match the jj
        /// `git.private-commits` revset.
        #[arg(long)]
        pub allow_private: bool,
    }
}

/// Revisions named like auto-merge values are reserved so that the space form
/// `--auto-merge all` fails at parse time instead of silently meaning a bare
/// `--auto-merge` plus a revision called `all`. The explicit form is
/// `--auto-merge=all`.
fn reject_reserved_rev(value: &str) -> Result<String, String> {
    if AutoMergeMode::from_keyword(value).is_some() {
        Err(format!(
            "`{value}` is an auto-merge value; use `--auto-merge={value}` to select it"
        ))
    } else {
        Ok(value.to_string())
    }
}

/// Run the full pr-create flow.
///
/// # Errors
///
/// Returns an error from any step (rev resolution, GH API, push, editor, etc.).
#[expect(clippy::too_many_lines)]
pub async fn run(model: &impl Model, args: &CreateArgs) -> Result<()> {
    let jj = model.jj();
    let gh = model.gh().await?;
    let editor = model.editor();
    let args @ CreateArgs {
        globals:
            GlobalOpts {
                remote,
                upstream_remote,
                verbose: _,
                quiet: _,
                log_level: _,
                gh_askpass: _,
                askpass_timeout_secs: _,
            },
        revs,
        base,
        draft,
        auto_merge,
        editor: editor_argv,
        no_edit,
        auto_merge_method,
        template: _,
        show_diffs,
        template_file: _,
        // these are resolved by clap/macro into positive fields or standalone control flags
        no_diffs: _,
        no_auto_merge: _,
        no_draft: _,
        no_template: _,
        pick_title,
        title_template,
        // stack linking control
        no_stack: _,
        auto_stack,
        // push control
        no_push: _,
        auto_push,
        allow_private,
        // title source
        default_title_source,
    } = args;

    let upstream_remote = crate::gh::remote::resolved_upstream_remote(upstream_remote);
    let (remote, target) = model.resolve_target(remote, Some(upstream_remote)).await?;

    // If it contains private commits, bail _before opening the editor_
    // so the user doesn't type PR description(s) only for it to fail
    // after that; tell the user the problem ahead of time before
    // they waste time editing the PR
    if !allow_private {
        ensure_no_private_commits(jj, revs, &remote).await?;
    }

    let mut created_prs = Vec::with_capacity(revs.len());

    for rev in revs {
        let created = create_single_pr(
            jj,
            gh,
            editor,
            args,
            rev,
            base,
            draft,
            auto_merge,
            editor_argv.as_ref(),
            no_edit,
            auto_merge_method,
            show_diffs,
            pick_title,
            title_template,
            default_title_source,
            &remote,
            &target,
            *auto_stack,
            *auto_push,
            &created_prs,
        )
        .await?;
        created_prs.push(created);
    }

    // A summary block we format ourselves, so it goes out as plain UI rather
    // than through the logger, which would prefix and recolor every line.
    if created_prs.len() > 1 {
        let links = created_prs
            .iter()
            .map(|pr| (pr.number, pr.html_url.clone()))
            .collect::<PrLinks>();
        logging::ui!("\nCreated {} PRs:", created_prs.len());
        for pr in &created_prs {
            logging::ui!("  {}", links.number(Stream::Stderr, pr.number));
        }
    }

    let auto_merge_requests = created_prs
        .iter()
        .filter_map(|pr| pr.auto_merge.clone())
        .collect::<Vec<_>>();

    if !*auto_stack {
        // No linking to wait for: each PR is its own endpoint.
        crate::commands::pr::auto_merge::apply_created_auto_merge(
            gh,
            &target,
            &auto_merge_requests,
            None,
        )
        .await?;
        return Ok(());
    }

    // Detect chains among all local PRs, not just the created ones, so new
    // PRs on top of an existing stack fold into it rather than forming a
    // separate stack beside it.
    let status = crate::ui::status::push("Detecting stack chains");
    let (pr_details, head_to_local) =
        gather_stack_inputs(jj, gh, &remote, &target, &created_prs).await?;
    let outcome = link_stacks(gh, jj, &target, &pr_details, &head_to_local).await;
    drop(status);

    finish_after_linking(gh, &target, &pr_details, &auto_merge_requests, outcome).await
}

/// Print the linking result and apply deferred auto-merge when linking
/// succeeded. A failure or declined confirmation leaves the PRs in place but
/// skips auto-merge, since the stack topology they would use is unknown.
async fn finish_after_linking(
    gh: &impl Gh,
    target: &crate::gh::remote::Target,
    pr_details: &[crate::gh::PrDetails],
    auto_merge_requests: &[CreatedAutoMerge],
    outcome: Result<LinkOutcome>,
) -> Result<()> {
    let links = PrLinks::from_details(pr_details);
    match outcome {
        Ok(LinkOutcome::Linked(results)) => {
            crate::commands::pr::stack::print_stack_results(&links, &results);
            // Linking populates `stack_number`; re-read it so the auto-merge
            // request goes through the resulting GitHub stack's tip.
            let numbers = pr_details.iter().map(|pr| pr.number).collect::<Vec<_>>();
            let linked = fetch_pr_details(gh, target, &numbers).await;
            crate::commands::pr::auto_merge::apply_created_auto_merge(
                gh,
                target,
                auto_merge_requests,
                Some(&linked),
            )
            .await?;
        }
        Ok(LinkOutcome::NoChains) => {
            crate::commands::pr::stack::print_stack_results(&links, &[]);
            crate::commands::pr::auto_merge::apply_created_auto_merge(
                gh,
                target,
                auto_merge_requests,
                None,
            )
            .await?;
        }
        Ok(LinkOutcome::Skipped) => {
            log::info!("Skipping auto-merge; the PRs were still created");
        }
        Err(e) => {
            log::warn!("Failed to link PR stacks: {e:#}");
            log::info!("Skipping auto-merge; the PRs were still created");
        }
    }
    Ok(())
}

/// Synthesized pre-edit frontmatter: everything `create_pr` already set is
/// carried over, so only labels/reviewers are applied here. Auto-merge is
/// intentionally unchanged; it is applied later, after stack linking.
fn metadata_before_fm(final_fm: &Frontmatter) -> Frontmatter {
    Frontmatter {
        labels: vec![],
        reviewers: vec![],
        ..final_fm.clone()
    }
}

/// Gather the inputs for post-create stack detection: full details for every
/// local PR (all pushed bookmarks, plus any just-created PR the listing
/// hasn't caught up to yet) and a head-branch -> local-commit-id map.
///
/// Individual detail fetches that fail are logged and skipped: the PRs are
/// already created by this point, so stack linking stays best-effort.
async fn gather_stack_inputs(
    jj: &impl Jj,
    gh: &impl Gh,
    remote: &str,
    target: &crate::gh::remote::Target,
    created_prs: &[CreatedPr],
) -> Result<(Vec<crate::gh::PrDetails>, HashMap<String, String>)> {
    let bookmarks = jj.pushed_bookmarks(remote).await?;
    let branch_names = bookmarks
        .iter()
        .map(|b| b.name.clone())
        .collect::<Vec<String>>();
    let all_prs = gh
        .local_pulls(
            &target.owner,
            &target.repo,
            target.origin_owner(),
            &branch_names,
        )
        .await?;

    let head_to_local = bookmarks
        .iter()
        .map(|b| (b.name.clone(), b.local_commit_id.clone()))
        .collect::<HashMap<String, String>>();

    let mut numbers = all_prs.iter().map(|pr| pr.number).collect::<Vec<u64>>();
    for created in created_prs {
        if !numbers.contains(&created.number) {
            numbers.push(created.number);
        }
    }
    let pr_details = fetch_pr_details(gh, target, &numbers).await;
    Ok((pr_details, head_to_local))
}

/// Fetch full PR details for a list of PR numbers, logging warnings for failures.
async fn fetch_pr_details(
    gh: &impl Gh,
    target: &crate::gh::remote::Target,
    pr_numbers: &[u64],
) -> Vec<crate::gh::PrDetails> {
    let mut details = Vec::with_capacity(pr_numbers.len());
    for &pr_number in pr_numbers {
        if let Ok(d) = gh
            .get_pr(&target.owner, &target.repo, pr_number)
            .await
            .inspect_err(|e| {
                log::warn!("Failed to fetch PR #{pr_number} for stack detection: {e:#}");
            })
        {
            details.push(d);
        }
    }
    details
}

/// Outcome of the post-create linking attempt, which decides whether auto-merge
/// can be applied to the resulting GitHub stacks.
enum LinkOutcome {
    /// No chains were detected; the created PRs are standalone.
    NoChains,
    /// Chains were linked, with the result of each.
    Linked(Vec<crate::gh::stack_create::ChainResult>),
    /// Linking was declined (or there was no TTY to ask); nothing was linked.
    Skipped,
}

/// Detect stack chains among the given PRs and create stacks on GitHub.
///
/// Linking is best-effort: the PRs themselves are already created by the time
/// this runs, so a stack failure is reported but does not fail the command.
///
/// Base refs are only realigned *within* a chain, by
/// [`crate::gh::stack_create::create_stacks`]. The bottom PR keeps whatever
/// base the user chose in the editor; reconciling every base against the graph
/// is `jj-gh pr stack`'s job, not something `pr create` should do behind the
/// user's back.
async fn link_stacks(
    gh: &impl Gh,
    jj: &impl Jj,
    target: &crate::gh::remote::Target,
    pr_details: &[crate::gh::PrDetails],
    head_to_local_commit: &HashMap<String, String>,
) -> Result<LinkOutcome> {
    let shape = crate::gh::stack_detect::detect(pr_details, jj, head_to_local_commit, None).await?;
    if shape.chains.is_empty() {
        return Ok(LinkOutcome::NoChains);
    }
    let existing_stacks = gh.list_stacks(&target.owner, &target.repo).await?;

    // Unlike `pr stack`, creation has no preflight plan to confirm. A reshape
    // that cancels an existing auto-merge request needs its own consent; a
    // decline (or no TTY to ask in) leaves the PRs created but unlinked.
    let blocked = crate::gh::stack_create::stacks_blocked_by_auto_merge(
        &shape.chains,
        pr_details,
        &existing_stacks,
    );
    if !crate::commands::pr::stack::confirm_cancel_auto_merge(&blocked, &existing_stacks)? {
        log::info!("Skipping stack linking; the PRs were still created");
        return Ok(LinkOutcome::Skipped);
    }

    Ok(LinkOutcome::Linked(
        crate::gh::stack_create::create_stacks(
            gh,
            target,
            &shape.chains,
            pr_details,
            &existing_stacks,
            true,
        )
        .await?,
    ))
}

/// Check if any commit that `jj git push` would upload for `revs` matches the
/// user's `git.private-commits` revset. Returns `Ok(())` if the revset does **not**
/// contain private commits, and `Err` otherwise.
async fn ensure_no_private_commits(jj: &impl Jj, revs: &[String], remote: &str) -> Result<()> {
    let Some(private_commits) = jj.private_commits_revset().await? else {
        return Ok(());
    };
    let _status = crate::ui::status::push("Checking for private commits");
    let revset = private_check_revset(revs, remote, &private_commits);
    let listing = jj
        .eval_template(&revset, PRIVATE_LISTING_TEMPLATE, None, false, false)
        .await
        .context("checking for private commits")?;
    if listing.trim().is_empty() {
        return Ok(());
    }
    bail!(private_commits_error(&listing));
}

/// Build a revset expression that is the intersection of `revs` and the `private_commits` revset.
/// You can use this revset to check if the input contains private commits.
fn private_check_revset(revs: &[String], remote: &str, private_commits: &str) -> String {
    let heads = revs
        .iter()
        .map(|rev| format!("({rev})"))
        .collect::<Vec<_>>()
        .join(" | ");
    format!(
        "(::({heads}) ~ ::remote_bookmarks(remote=exact:{remote})) & ({private_commits})",
        remote = quote_jj(remote),
    )
}

/// Render the bail message for commits matching `git.private-commits`.
fn private_commits_error(listing: &str) -> String {
    let lines = listing
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>();
    let (plural, verb) = if lines.len() == 1 {
        ("", "matches")
    } else {
        ("s", "match")
    };
    let listing = lines
        .iter()
        .map(|line| format!("  {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "cannot create PR: {count} commit{plural} {verb} your `git.private-commits` revset:\n\
         {listing}\n\
         Hint: did you forget to rebase some commits?",
        count = lines.len(),
    )
}

/// Detect the chain containing `this_bookmark` and return bookmarks of PRs
/// below it whose remote target is behind. Only these need a second push
/// after the current rev was already pushed.
#[expect(clippy::too_many_lines)]
async fn stale_chain_bookmarks(
    jj: &impl Jj,
    gh: &impl Gh,
    remote: &str,
    target: &crate::gh::remote::Target,
    this_bookmark: &str,
    created_prs: &[CreatedPr],
) -> Result<Vec<String>> {
    let bookmarks = jj.pushed_bookmarks(remote).await?;
    let branch_names = bookmarks.iter().map(|b| b.name.clone()).collect::<Vec<_>>();
    let all_prs = gh
        .local_pulls(
            &target.owner,
            &target.repo,
            target.origin_owner(),
            &branch_names,
        )
        .await?;

    let head_to_local = bookmarks
        .iter()
        .map(|b| (b.name.clone(), b.local_commit_id.clone()))
        .collect::<HashMap<_, _>>();

    // Fetch full details for all local PRs; individual failures are skipped.
    let mut pr_details = Vec::with_capacity(all_prs.len());
    for pr in &all_prs {
        if let Ok(d) = gh.get_pr(&target.owner, &target.repo, pr.number).await {
            pr_details.push(d);
        }
    }

    // Add previously created PRs from this run that may not have been
    // picked up by `local_pulls` yet (GitHub indexing lag).
    for created in created_prs {
        if all_prs.iter().any(|pr| pr.number == created.number) {
            continue;
        }

        let Some(head_ref) = &created.bookmark else {
            continue;
        };

        let Some(sha) = head_to_local.get(head_ref) else {
            continue;
        };

        pr_details.push(PrDetails {
            number: created.number,
            head_ref: head_ref.clone(),
            head_sha: sha.clone(),
            base_ref: String::new(),
            title: String::new(),
            html_url: created.html_url.clone(),
            is_draft: false,
            auto_merge_request: None,
            stack_auto_merge_request: None,
            base_sha: String::new(),
            head_user_login: None,
            head_repo_name: None,
            graphql_node_id: String::new(),
            base_has_merge_queue: false,
            labels: vec![],
            reviewers: vec![],
            body: String::new(),
            stack_number: None,
            stack_base_ref: None,
            stack_position: None,
        });
    }

    // Add the current rev's entry so stack_detect sees it.
    if let Some(sha) = head_to_local.get(this_bookmark) {
        pr_details.push(PrDetails {
            number: 0,
            head_ref: this_bookmark.to_string(),
            head_sha: sha.clone(),
            base_ref: String::new(),
            title: String::new(),
            html_url: String::new(),
            is_draft: false,
            auto_merge_request: None,
            stack_auto_merge_request: None,
            base_sha: String::new(),
            head_user_login: None,
            head_repo_name: None,
            graphql_node_id: String::new(),
            base_has_merge_queue: false,
            labels: vec![],
            reviewers: vec![],
            body: String::new(),
            stack_number: None,
            stack_base_ref: None,
            stack_position: None,
        });
    }

    let trunk = jj.trunk_branch().await.ok().flatten();
    let shape = stack_detect::detect(&pr_details, jj, &head_to_local, trunk.as_deref()).await?;

    // Find the chain that contains this rev's bookmark, and collect
    // bookmarks of PRs below it (not including this one, which was just pushed).
    let head_to_pr = pr_details
        .iter()
        .map(|pr| (pr.head_ref.clone(), pr.number))
        .collect::<HashMap<_, _>>();
    let this_pr_number = head_to_pr.get(this_bookmark);

    for chain in &shape.chains {
        if this_pr_number.is_some_and(|n| chain.contains(n)) {
            let mut stale = Vec::new();
            for &pr_number in chain {
                if this_pr_number.is_some_and(|n| *n == pr_number) {
                    break;
                }
                if let Some(pr) = pr_details.iter().find(|p| p.number == pr_number) {
                    let remote_sha = jj.remote_bookmark_sha(&pr.head_ref, remote).await?;
                    let local_sha = head_to_local.get(&pr.head_ref);
                    if remote_sha.as_deref() != local_sha.map(String::as_str) {
                        stale.push(pr.head_ref.clone());
                    }
                }
            }
            return Ok(stale);
        }
    }

    Ok(Vec::new())
}

/// Create a single PR for one revision.
#[expect(clippy::too_many_lines)]
#[expect(clippy::too_many_arguments)]
async fn create_single_pr(
    jj: &impl Jj,
    gh: &impl Gh,
    editor: &impl crate::editor::Editor,
    args: &CreateArgs,
    rev: &str,
    base: &crate::util::EvalWithCfgFallback<String>,
    draft: &bool,
    auto_merge: &AutoMergeMode,
    editor_argv: Option<&crate::util::ShellCommand>,
    no_edit: &bool,
    auto_merge_method: &AutoMergeMethod,
    show_diffs: &bool,
    pick_title: &bool,
    title_template: &str,
    default_title_source: &crate::config::DefaultTitleSource,
    remote: &str,
    target: &crate::gh::remote::Target,
    auto_stack: bool,
    auto_push: bool,
    created_prs: &[CreatedPr],
) -> Result<CreatedPr> {
    if *pick_title {
        crate::ui::tui::require_tty("--pick-title")?;
    }

    let status = crate::ui::status::push("Resolving revision");
    let info = jj.resolve_rev(rev).await?;
    let existing_branch = info.bookmarks.first().cloned();

    // Pre-flight only when we already have a bookmark; an unpushed rev can't have
    // a matching open PR.
    if let Some(branch) = &existing_branch {
        status.set_message("Checking for existing PR");
        let head_spec = target.head_spec(branch);
        let existing = gh
            .find_open_pr(&target.owner, &target.repo, &head_spec)
            .await?;
        if let Some(existing) = existing {
            drop(status);
            log::info!(
                "PR #{} is already {} for `{}`: {}",
                existing.number,
                existing.state,
                head_spec,
                existing.title,
            );
            crate::ui::print_url(&existing.html_url);
            return Ok(CreatedPr {
                number: existing.number,
                html_url: existing.html_url,
                bookmark: None,
                auto_merge: None,
            });
        }
    }

    // Jujutsu gives us the revision for an automatic base. For an explicit or
    // configured base, find the revision on the target remote. A local bookmark
    // with the same name can point to a different revision.
    status.set_message("Detecting base branch");
    let (base_branch, local_base_rev) = if let Some(branch) = base.cli() {
        (branch.clone(), None)
    } else if let Some(ancestor) = jj.stacked_ancestor_bookmark(rev).await? {
        (ancestor.clone(), Some(ancestor))
    } else if let Some(trunk) = jj
        .trunk_branch()
        .await
        .inspect_err(|e| log::debug!("could not detect trunk bookmark: {e:#}"))
        .ok()
        .flatten()
    {
        (trunk, Some("trunk()".to_string()))
    } else if let Some(branch) = base.fallback() {
        (branch.clone(), None)
    } else {
        bail!(
            "could not detect base branch: `--base` not passed, no ancestor \
             bookmark on the stack, jj `trunk()` resolves to nothing, and \
             `default_base_branch` is not set in config"
        );
    };

    status.set_message("Verifying base branch on GitHub");
    let base_lookup = gh
        .lookup_base(&target.owner, &target.repo, &base_branch)
        .await?;
    if !base_lookup.branch_exists {
        return Err(anyhow!(
            "base branch `{base_branch}` does not exist on {}/{}",
            target.owner,
            target.repo,
        ));
    }
    let base_display = target.base_spec(&base_branch);

    let base_rev = if let Some(base_rev) = local_base_rev {
        base_rev
    } else {
        status.set_message("Resolving base revision");
        jj.remote_bookmark_sha(&base_branch, remote)
            .await?
            .with_context(|| {
                format!(
                    "base branch `{base_branch}` exists on GitHub, but the local repository does \
                     not have `{base_branch}@{remote}`; fetch that remote and try again"
                )
            })?
    };
    let title_revset = jj::title_base_revset(rev, &base_rev);
    status.set_message("Generating title candidates");
    let candidates = resolve_title_candidates(jj, &title_revset, title_template).await?;
    drop(status);
    let default_title = if *pick_title {
        title_picker::pick(&candidates)?
    } else {
        let candidate = match default_title_source {
            DefaultTitleSource::Base => candidates.first(),
            DefaultTitleSource::Head => candidates.last(),
        }
        .context("no commits found in the PR revset")?;
        let source_label = match default_title_source {
            DefaultTitleSource::Base => "oldest",
            DefaultTitleSource::Head => "newest",
        };
        candidate
            .valid_title()
            .with_context(|| format!("{source_label} commit produced an invalid PR title"))?
            .to_string()
    };

    let status = crate::ui::status::push("Loading PR template");
    let raw_template = load_template_for(
        args,
        jj,
        &title_revset,
        &default_title,
        &base_display,
        existing_branch.as_deref(),
    )
    .await?;
    let initial_fm = Frontmatter {
        title: default_title,
        base: base_display,
        labels: vec![],
        reviewers: vec![],
        draft: *draft,
        auto_merge: Some(*auto_merge),
        auto_merge_method: *auto_merge_method,
        auto_merge_comment: None,
    };
    let (final_fm, body) = if *no_edit {
        drop(status);
        (initial_fm, raw_template.unwrap_or_default())
    } else {
        let editor_argv = editor::resolve_editor(editor_argv)?;
        let diff_preview = if *show_diffs {
            status.set_message("Rendering diff preview");
            jj.diff(&title_revset)
                .await
                .inspect_err(|e| log::debug!("could not render diff preview: {e:#}"))
                .ok()
        } else {
            None
        };
        let preview = diff_preview
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        drop(status);
        editor::round_trip(
            editor,
            &editor_argv,
            &initial_fm,
            raw_template.as_deref().unwrap_or_default(),
            preview,
        )
        .await?
    };
    final_fm.validate()?;
    let final_base_branch = remote::branch_from_base_spec(&target.owner, &final_fm.base)?;
    let final_base_lookup = if final_base_branch == base_branch {
        base_lookup
    } else {
        let lookup = gh
            .lookup_base(&target.owner, &target.repo, &final_base_branch)
            .await?;
        if !lookup.branch_exists {
            return Err(anyhow!(
                "base branch `{final_base_branch}` does not exist on {}/{}",
                target.owner,
                target.repo,
            ));
        }
        lookup
    };

    // Push bookmarks. When stacking with auto_push, first push this rev's
    // bookmark (handling the no-bookmark case with `-c <rev>`), then detect
    // the chain and push any stale bookmarks below it in one subprocess.
    // Otherwise fall back to the legacy single-rev push.
    let branch = if auto_stack && auto_push {
        jj.push(
            rev,
            existing_branch.as_deref(),
            remote.to_string(),
            args.allow_private,
        )
        .await?;

        let resolved = jj.resolve_rev(rev).await?;
        let branch = resolved
            .bookmarks
            .first()
            .ok_or_else(|| anyhow!("`jj git push` did not create a bookmark"))?
            .clone();

        let stale_below =
            stale_chain_bookmarks(jj, gh, remote, target, &branch, created_prs).await?;
        if !stale_below.is_empty() {
            jj.push_bookmarks(&stale_below, remote.to_string(), args.allow_private)
                .await?;
        }

        branch
    } else {
        jj.push(
            rev,
            existing_branch.as_deref(),
            remote.to_string(),
            args.allow_private,
        )
        .await?;

        let resolved = jj.resolve_rev(rev).await?;
        resolved
            .bookmarks
            .first()
            .ok_or_else(|| anyhow!("`jj git push` did not create a bookmark"))?
            .clone()
    };

    let status = crate::ui::status::push("Creating pull request");
    let head_spec = target.head_spec(&branch);

    status.set_message("Creating pull request");
    let created = gh
        .create_pr(CreatePrRequest {
            title: final_fm.title.clone(),
            body: body.clone(),
            draft: final_fm.draft,
            repo_node_id: final_base_lookup.repo_node_id,
            head: head_spec,
            base: final_base_branch,
        })
        .await?;

    // Synthesize "before" so the diff fires only for labels/reviewers. `create_pr`
    // already set title/body/base/draft, and auto-merge is deferred until after
    // stack linking, so every other field is carried over unchanged.
    let before_fm = metadata_before_fm(&final_fm);
    let ctx = ApplyChangesCtx {
        owner: &target.owner,
        repo: &target.repo,
        pr_number: created.number,
        pr_node_id: &created.node_id,
        before_label_ids: HashMap::new(),
        auto_merge_target: target,
        auto_merge_pr: AutoMergeTarget::created(
            created.number,
            &created.node_id,
            &created.html_url,
            created.base_has_merge_queue,
        ),
        auto_merge_before: final_fm.auto_merge,
    };
    status.set_message("Applying PR metadata");
    editor::apply_frontmatter_diff(gh, &ctx, &before_fm, &body, &final_fm, &body)
        .await
        .with_context(|| {
            format!(
                "PR created ({}), but applying metadata failed",
                created.html_url
            )
        })?;
    drop(status);

    crate::ui::print_url(&created.html_url);
    Ok(CreatedPr {
        number: created.number,
        html_url: created.html_url.clone(),
        bookmark: Some(branch.clone()),
        auto_merge: Some(CreatedAutoMerge::new(
            created.number,
            &created.node_id,
            &created.html_url,
            created.base_has_merge_queue,
            final_fm.auto_merge.unwrap_or(AutoMergeMode::False),
            final_fm.auto_merge_method,
        )),
    })
}

const TITLE_RECORD_OPEN: char = '\u{E010}';
const TITLE_RECORD_SEPARATOR: char = '\u{E011}';
const TITLE_RECORD_CLOSE: char = '\u{E012}';

#[derive(Debug, Clone)]
pub(crate) struct TitleCandidate {
    pub change_id: String,
    pub title: String,
}

impl TitleCandidate {
    pub(crate) fn valid_title(&self) -> Option<&str> {
        let title = self.title.trim();
        (!title.is_empty() && !title.contains(['\n', '\r'])).then_some(title)
    }
}

async fn resolve_title_candidates(
    jj: &impl Jj,
    title_revset: &str,
    title_template: &str,
) -> Result<Vec<TitleCandidate>> {
    let template = format!(
        r#""{TITLE_RECORD_OPEN}" ++ change_id.shortest(8) ++ "{TITLE_RECORD_SEPARATOR}" ++ ({title_template}) ++ "{TITLE_RECORD_CLOSE}""#
    );
    let rendered = jj
        .eval_template(title_revset, &template, None, true, false)
        .await
        .context("evaluating PR title template")?;
    parse_title_candidates(&rendered)
}

fn parse_title_candidates(rendered: &str) -> Result<Vec<TitleCandidate>> {
    let mut candidates = Vec::new();
    let mut rest = rendered;
    while let Some(open) = rest.find(TITLE_RECORD_OPEN) {
        rest = &rest[open + TITLE_RECORD_OPEN.len_utf8()..];
        let separator = rest
            .find(TITLE_RECORD_SEPARATOR)
            .context("malformed PR title candidate: missing separator")?;
        let change_id = &rest[..separator];
        rest = &rest[separator + TITLE_RECORD_SEPARATOR.len_utf8()..];
        let close = rest
            .find(TITLE_RECORD_CLOSE)
            .context("malformed PR title candidate: missing closing marker")?;
        let title = &rest[..close];
        rest = &rest[close + TITLE_RECORD_CLOSE.len_utf8()..];
        candidates.push(TitleCandidate {
            change_id: change_id.to_string(),
            title: title.to_string(),
        });
    }
    if candidates.is_empty() {
        bail!("no commits found in the PR revset");
    }
    Ok(candidates)
}

async fn load_template_for(
    args: &CreateArgs,
    jj: &impl Jj,
    title_revset: &str,
    default_title: &str,
    base: &str,
    head_branch: Option<&str>,
) -> Result<Option<String>> {
    let repository = jj.repository();
    let repo_root = match repository {
        Some(path) => PathBuf::from(path),
        None => std::env::current_dir().context("could not read cwd")?,
    };
    let fs = RealFs;
    let user_layer = config::user_layer_template(repository)?;
    let repo_layer = config::repo_layer_template(repository)?;
    match template::resolve_template_source(args, &repo_layer, &user_layer, &repo_root, &fs) {
        TemplateSource::None => Ok(None),
        TemplateSource::File(p) => template::load_template_file(&p, &fs),
        TemplateSource::JjTemplate(t) => {
            let oldest_rev_id = jj
                .eval_template(
                    title_revset,
                    r#"commit_id.short(40) ++ "\n""#,
                    None,
                    true,
                    false,
                )
                .await
                .context("resolving oldest commit id for `pr_oldest_rev_id` alias")?
                .lines()
                .next()
                .unwrap_or("")
                .to_string();
            let aliases = TemplateAliases::builder()
                .alias("pr_title", quote_jj(default_title))
                .alias("pr_base", quote_jj(base))
                .alias("pr_head_branch", quote_jj(head_branch.unwrap_or("")))
                .alias("pr_oldest_rev_id", quote_jj(&oldest_rev_id));
            let tmp = aliases.write_temp_config()?;
            let body = jj
                .eval_template(title_revset, &t, Some(tmp.path()), true, false)
                .await
                .context("evaluating PR body template")?;
            Ok(Some(body.trim_end_matches('\n').to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gh::{
        BaseLookup, CiStatus, PrCreated, PrDetails, PrSummary, PrWithCiStatus, PullRequestStack,
        UpdatePr, WorkflowRun,
    };
    use crate::jj::{CommitInfo, PushedBookmark};
    use std::path::Path;
    use std::sync::Mutex;

    #[derive(Debug, Clone)]
    struct EvalCall {
        revset: String,
        template: String,
    }

    struct FakeJj {
        private_commits: Option<String>,
        eval_template_return: String,
        eval_template_calls: Mutex<Vec<EvalCall>>,
        pushed: Vec<PushedBookmark>,
    }

    impl FakeJj {
        fn new(private_commits: Option<&str>, eval_template_return: &str) -> Self {
            Self {
                private_commits: private_commits.map(str::to_string),
                eval_template_return: eval_template_return.into(),
                eval_template_calls: Mutex::new(Vec::new()),
                pushed: Vec::new(),
            }
        }

        fn with_pushed_bookmarks(mut self, pushed: Vec<PushedBookmark>) -> Self {
            self.pushed = pushed;
            self
        }
    }

    impl Jj for FakeJj {
        fn default_remote(&self) -> Result<Option<String>> {
            unimplemented!("private-commit check does not call default_remote")
        }
        fn remote_names(&self) -> Result<Vec<String>> {
            unimplemented!("private-commit check does not call remote_names")
        }
        async fn resolve_rev(&self, _rev: &str) -> Result<CommitInfo> {
            unimplemented!("private-commit check does not call resolve_rev")
        }
        async fn resolve_revset(&self, _revset: &str) -> Result<Vec<CommitInfo>> {
            unimplemented!()
        }
        async fn stacked_ancestor_bookmark(&self, _rev: &str) -> Result<Option<String>> {
            unimplemented!("private-commit check does not call stacked_ancestor_bookmark")
        }
        async fn first_commit_description(&self, _revset: &str) -> Result<String> {
            unimplemented!("private-commit check does not call first_commit_description")
        }
        fn remote_url(&self, _name: &str) -> Result<Option<String>> {
            unimplemented!("private-commit check does not call remote_url")
        }
        async fn remote_bookmark_sha(&self, _: &str, _: &str) -> Result<Option<String>> {
            unimplemented!("private-commit check does not call remote_bookmark_sha")
        }
        async fn push(
            &self,
            _rev: &str,
            _bookmark: Option<&str>,
            _remote: String,
            _allow_private: bool,
        ) -> Result<()> {
            unimplemented!("private-commit check does not call push")
        }
        fn private_commits_revset(&self) -> impl Future<Output = Result<Option<String>>> {
            std::future::ready(Ok(self.private_commits.clone()))
        }
        async fn trunk_branch(&self) -> Result<Option<String>> {
            unimplemented!("private-commit check does not call trunk_branch")
        }
        async fn git_import(&self) -> Result<()> {
            unimplemented!("private-commit check does not call git_import")
        }
        fn pushed_bookmarks(
            &self,
            _remote: &str,
        ) -> impl Future<Output = Result<Vec<PushedBookmark>>> {
            std::future::ready(Ok(self.pushed.clone()))
        }
        fn eval_template(
            &self,
            revset: &str,
            template: &str,
            _config_file: Option<&Path>,
            _reversed: bool,
            _color: bool,
        ) -> impl Future<Output = Result<String>> {
            self.eval_template_calls.lock().unwrap().push(EvalCall {
                revset: revset.into(),
                template: template.into(),
            });
            std::future::ready(Ok(self.eval_template_return.clone()))
        }
        async fn diff(&self, _revset: &str) -> Result<String> {
            unimplemented!("private-commit check does not call diff")
        }
        async fn pr_diff(&self, _: &str, _: &str) -> Result<String> {
            unimplemented!("private-commit check does not call pr_diff")
        }
        async fn push_bookmarks(
            &self,
            _bookmarks: &[String],
            _remote: String,
            _allow_private: bool,
        ) -> Result<()> {
            unimplemented!("private-commit check does not call push_bookmarks")
        }
    }

    /// Gh fake for `gather_stack_inputs`: `local_pulls` lists the PRs in
    /// `pull_numbers` and `get_pr` serves details from a map, erroring for
    /// numbers absent from it.
    struct FakeGh {
        pull_numbers: Vec<u64>,
        details: HashMap<u64, PrDetails>,
    }

    impl Gh for FakeGh {
        async fn find_open_pr(&self, _: &str, _: &str, _: &str) -> Result<Option<PrSummary>> {
            unimplemented!()
        }
        async fn lookup_base(&self, _: &str, _: &str, _: &str) -> Result<BaseLookup> {
            unimplemented!()
        }
        async fn create_pr(&self, _: CreatePrRequest) -> Result<PrCreated> {
            unimplemented!()
        }
        async fn add_reviewers(
            &self,
            _: &str,
            _: &str,
            _: u64,
            _: Vec<crate::gh::Reviewer>,
        ) -> Result<()> {
            unimplemented!()
        }
        async fn remove_reviewers(
            &self,
            _: &str,
            _: &str,
            _: u64,
            _: Vec<crate::gh::Reviewer>,
        ) -> Result<()> {
            unimplemented!()
        }
        async fn add_labels(&self, _: &str, _: &str, _: u64, _: &[String]) -> Result<()> {
            unimplemented!()
        }
        async fn remove_labels(&self, _: &str, _: &[String]) -> Result<()> {
            unimplemented!()
        }
        async fn update_pr(&self, _: UpdatePr) -> Result<()> {
            unimplemented!()
        }
        async fn set_draft(&self, _: &str, _: bool) -> Result<()> {
            unimplemented!()
        }
        async fn disable_auto_merge(&self, _: &str, _: bool) -> Result<()> {
            unimplemented!()
        }
        fn get_pr(&self, _: &str, _: &str, number: u64) -> impl Future<Output = Result<PrDetails>> {
            std::future::ready(
                self.details
                    .get(&number)
                    .cloned()
                    .ok_or_else(|| anyhow!("no details for PR #{number}")),
            )
        }
        async fn get_pr_diff(&self, _: &str, _: &str, _: u64) -> Result<String> {
            unimplemented!()
        }
        async fn enable_auto_merge(&self, _: &str, _: AutoMergeMethod, _: bool) -> Result<()> {
            unimplemented!()
        }
        fn local_pulls(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: &[String],
        ) -> impl Future<Output = Result<Vec<PrWithCiStatus>>> {
            std::future::ready(Ok(self
                .pull_numbers
                .iter()
                .copied()
                .map(listed_pr)
                .collect()))
        }
        async fn list_workflow_runs_for_sha(
            &self,
            _: &str,
            _: &str,
            _: &str,
        ) -> Result<Vec<WorkflowRun>> {
            unimplemented!()
        }
        async fn list_jobs_for_run(
            &self,
            _: &str,
            _: &str,
            _: u64,
        ) -> Result<Vec<crate::gh::WorkflowJob>> {
            unimplemented!()
        }
        async fn cancel_workflow_run(&self, _: &str, _: &str, _: u64) -> Result<()> {
            unimplemented!()
        }
        async fn rerun_workflow_run(&self, _: &str, _: &str, _: u64) -> Result<()> {
            unimplemented!()
        }
        async fn rerun_failed_jobs(&self, _: &str, _: &str, _: u64) -> Result<()> {
            unimplemented!()
        }
        async fn create_stack(&self, _: &str, _: &str, _: &[u64]) -> Result<PullRequestStack> {
            unimplemented!()
        }
        async fn append_to_stack(
            &self,
            _: &str,
            _: &str,
            _: u64,
            _: &[u64],
        ) -> Result<PullRequestStack> {
            unimplemented!()
        }
        async fn unstack_prs(&self, _: &str, _: &str, _: u64) -> Result<Option<PullRequestStack>> {
            unimplemented!()
        }
        async fn list_stacks(&self, _: &str, _: &str) -> Result<Vec<PullRequestStack>> {
            unimplemented!()
        }
        async fn get_stack(&self, _: &str, _: &str, _: u64) -> Result<PullRequestStack> {
            unimplemented!()
        }
    }

    fn bookmark(name: &str, local_commit_id: &str) -> PushedBookmark {
        PushedBookmark {
            name: name.into(),
            local_commit_id: local_commit_id.into(),
        }
    }

    fn listed_pr(number: u64) -> PrWithCiStatus {
        PrWithCiStatus {
            id: format!("node-{number}"),
            number,
            url: format!("https://github.com/o/r/pull/{number}"),
            title: format!("PR {number}"),
            head_ref_name: format!("branch-{number}"),
            head_owner: Some("o".into()),
            head_sha: format!("sha{number}"),
            base_ref_name: "main".into(),
            is_draft: false,
            merged: false,
            is_in_merge_queue: false,
            ci_status: CiStatus::None,
            check_counts: crate::gh::CheckCounts::default(),
            auto_merge_enabled: false,
        }
    }

    fn details(number: u64) -> PrDetails {
        PrDetails {
            number,
            head_ref: format!("branch-{number}"),
            head_sha: format!("sha{number}"),
            base_ref: "main".into(),
            title: format!("PR {number}"),
            html_url: format!("https://github.com/o/r/pull/{number}"),
            is_draft: false,
            auto_merge_request: None,
            stack_auto_merge_request: None,
            base_sha: "base".into(),
            head_user_login: None,
            head_repo_name: None,
            graphql_node_id: format!("node-{number}"),
            base_has_merge_queue: false,
            labels: vec![],
            reviewers: vec![],
            body: String::new(),
            stack_number: None,
            stack_base_ref: None,
            stack_position: None,
        }
    }

    fn created(number: u64) -> CreatedPr {
        CreatedPr {
            number,
            html_url: format!("https://github.com/o/r/pull/{number}"),
            bookmark: Some(format!("branch-{number}")),
            auto_merge: None,
        }
    }

    fn gather_target() -> remote::Target {
        remote::target("git@github.com:o/r.git", None).unwrap()
    }

    fn gather_numbers(gathered: &[PrDetails]) -> Vec<u64> {
        gathered.iter().map(|d| d.number).collect()
    }

    #[test]
    fn metadata_before_fm_defers_auto_merge_and_keeps_metadata() {
        let final_fm = Frontmatter {
            title: "title".into(),
            base: "main".into(),
            labels: vec!["bug".into()],
            reviewers: vec![crate::gh::Reviewer::parse("@alice").unwrap()],
            draft: true,
            auto_merge: Some(AutoMergeMode::All),
            auto_merge_method: AutoMergeMethod::Squash,
            auto_merge_comment: None,
        };

        let before = metadata_before_fm(&final_fm);
        assert_eq!(before.auto_merge, final_fm.auto_merge);
        assert_eq!(before.auto_merge_method, final_fm.auto_merge_method);
        assert_eq!(before.title, final_fm.title);
        assert_eq!(before.base, final_fm.base);
        assert!(before.draft);
        assert_eq!(before.labels, [] as [String; 0]);
        assert_eq!(before.reviewers, [] as [crate::gh::Reviewer; 0]);
    }

    #[tokio::test]
    async fn gather_covers_all_local_prs_not_just_created() {
        // A 5-stack already on GitHub plus 2 freshly created PRs: detection
        // input must contain all 7 so the new PRs chain onto the old stack
        // instead of forming a separate one.
        let jj = FakeJj::new(None, "").with_pushed_bookmarks(
            (1..=7)
                .map(|n| bookmark(&format!("branch-{n}"), &format!("local{n}")))
                .collect(),
        );
        let gh = FakeGh {
            pull_numbers: (1..=7).collect(),
            details: (1..=7).map(|n| (n, details(n))).collect(),
        };

        let (gathered, head_to_local) = gather_stack_inputs(
            &jj,
            &gh,
            "origin",
            &gather_target(),
            &[created(6), created(7)],
        )
        .await
        .unwrap();

        assert_eq!(gather_numbers(&gathered), (1..=7).collect::<Vec<u64>>());
        assert_eq!(head_to_local.len(), 7);
        assert_eq!(head_to_local["branch-3"], "local3");
    }

    #[tokio::test]
    async fn gather_adds_created_prs_missing_from_listing() {
        // The listing can lag right after creation; the created PRs must
        // still be fetched individually.
        let jj = FakeJj::new(None, "").with_pushed_bookmarks(
            (1..=7)
                .map(|n| bookmark(&format!("branch-{n}"), &format!("local{n}")))
                .collect(),
        );
        let gh = FakeGh {
            pull_numbers: (1..=5).collect(),
            details: (1..=7).map(|n| (n, details(n))).collect(),
        };

        let (gathered, _) = gather_stack_inputs(
            &jj,
            &gh,
            "origin",
            &gather_target(),
            &[created(6), created(7)],
        )
        .await
        .unwrap();

        assert_eq!(gather_numbers(&gathered), (1..=7).collect::<Vec<u64>>());
    }

    #[tokio::test]
    async fn gather_skips_prs_whose_details_fetch_fails() {
        let jj = FakeJj::new(None, "").with_pushed_bookmarks(
            (1..=3)
                .map(|n| bookmark(&format!("branch-{n}"), &format!("local{n}")))
                .collect(),
        );
        let gh = FakeGh {
            pull_numbers: (1..=3).collect(),
            details: [1, 3].into_iter().map(|n| (n, details(n))).collect(),
        };

        let (gathered, _) =
            gather_stack_inputs(&jj, &gh, "origin", &gather_target(), &[created(3)])
                .await
                .unwrap();

        assert_eq!(gather_numbers(&gathered), vec![1, 3]);
    }

    #[tokio::test]
    async fn private_check_skipped_when_config_unset() {
        let jj = FakeJj::new(None, "");
        ensure_no_private_commits(&jj, &["@-".into()], "origin")
            .await
            .unwrap();
        assert!(jj.eval_template_calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn private_check_passes_when_no_commits_match() {
        let jj = FakeJj::new(Some(r#"description(glob:"wip:*")"#), "\n");
        ensure_no_private_commits(&jj, &["@-".into(), "xyz".into()], "origin")
            .await
            .unwrap();

        let calls = jj.eval_template_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].revset,
            r#"(::((@-) | (xyz)) ~ ::remote_bookmarks(remote=exact:"origin")) & (description(glob:"wip:*"))"#
        );
        assert_eq!(calls[0].template, PRIVATE_LISTING_TEMPLATE);
    }

    #[tokio::test]
    async fn private_check_bails_listing_matching_commits() {
        let jj = FakeJj::new(
            Some(r#"description(glob:"wip:*")"#),
            "abcdefgh wip: experiment\nqrstuvwx wip: more hacks\n",
        );
        let err = ensure_no_private_commits(&jj, &["@-".into()], "origin")
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("2 commits match"), "unexpected message: {err}");
        assert!(err.contains("  abcdefgh wip: experiment\n"));
        assert!(err.contains("  qrstuvwx wip: more hacks\n"));
        assert!(err.contains("Hint: did you forget to rebase some commits?"));
    }

    #[test]
    fn private_commits_error_singular() {
        let msg = private_commits_error("abcdefgh wip: experiment\n");
        assert!(
            msg.contains("1 commit matches"),
            "unexpected message: {msg}"
        );
    }

    #[test]
    fn private_check_revset_quotes_remote() {
        let revset = private_check_revset(&["@-".into()], r#"we"ird"#, "none()");
        assert_eq!(
            revset,
            r#"(::((@-)) ~ ::remote_bookmarks(remote=exact:"we\"ird")) & (none())"#
        );
    }

    #[test]
    fn title_candidate_requires_single_nonempty_line() {
        let valid = TitleCandidate {
            change_id: "abcdefgh".into(),
            title: "  good title  ".into(),
        };
        assert_eq!(valid.valid_title(), Some("good title"));

        for title in ["", " \t ", "first\nsecond", "first\rsecond"] {
            let invalid = TitleCandidate {
                change_id: "abcdefgh".into(),
                title: title.into(),
            };
            assert!(invalid.valid_title().is_none());
        }
    }

    #[test]
    fn parses_marker_delimited_title_candidates() {
        let rendered = format!(
            "{TITLE_RECORD_OPEN}abc{TITLE_RECORD_SEPARATOR}one{TITLE_RECORD_CLOSE}\
             {TITLE_RECORD_OPEN}def{TITLE_RECORD_SEPARATOR}two\nlines{TITLE_RECORD_CLOSE}"
        );
        let candidates = parse_title_candidates(&rendered).unwrap();
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].change_id, "abc");
        assert_eq!(candidates[1].title, "two\nlines");
    }

    #[test]
    fn rejects_empty_candidate_set() {
        assert!(parse_title_candidates("").is_err());
    }

    #[test]
    fn title_source_base_selects_first_candidate() {
        let candidates = [
            TitleCandidate {
                change_id: "first".into(),
                title: "First commit".into(),
            },
            TitleCandidate {
                change_id: "second".into(),
                title: "Second commit".into(),
            },
            TitleCandidate {
                change_id: "third".into(),
                title: "Third commit".into(),
            },
        ];

        let candidate = match crate::config::DefaultTitleSource::Base {
            crate::config::DefaultTitleSource::Base => candidates.first(),
            crate::config::DefaultTitleSource::Head => candidates.last(),
        }
        .unwrap();

        assert_eq!(candidate.change_id, "first");
        assert_eq!(candidate.title, "First commit");
    }

    #[test]
    fn title_source_head_selects_last_candidate() {
        let candidates = [
            TitleCandidate {
                change_id: "first".into(),
                title: "First commit".into(),
            },
            TitleCandidate {
                change_id: "second".into(),
                title: "Second commit".into(),
            },
            TitleCandidate {
                change_id: "third".into(),
                title: "Third commit".into(),
            },
        ];

        let candidate = match crate::config::DefaultTitleSource::Head {
            crate::config::DefaultTitleSource::Base => candidates.first(),
            crate::config::DefaultTitleSource::Head => candidates.last(),
        }
        .unwrap();

        assert_eq!(candidate.change_id, "third");
        assert_eq!(candidate.title, "Third commit");
    }
}
