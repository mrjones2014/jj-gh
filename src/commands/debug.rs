//! Diagnostic subcommands. Used to inspect resolved state without mutating anything.

use crate::{
    auth,
    cli::{DebugAction, GlobalOpts, GlobalOptsInput},
    config::{self, Config},
    gh::{Gh, pr_lookup, real::OctocrabGh},
    git::url::parse_owner_repo,
    jj::{self, CommitInfo, Jj, JjExt, real::JjCli},
};
use anyhow::Result;

/// Dispatch a `jj-gh debug` invocation.
///
/// # Errors
///
/// Returns an error from the underlying operation; for `auth` this means token
/// resolution failed, for `rev`/`pr-lookup` the jj or GH read failed.
pub async fn dispatch(
    global: GlobalOptsInput,
    repository: Option<String>,
    action: DebugAction,
) -> Result<()> {
    let (globals, config) = resolve_globals(global, repository.as_deref())?;
    match action {
        DebugAction::Config => {
            println!("{config:#?}");
            Ok(())
        }
        DebugAction::Auth => check_auth(&globals, &config).await,
        DebugAction::Rev { rev } => print_rev(&globals, &config, repository, &rev).await,
        DebugAction::PrLookup { rev } => print_pr_lookup(&globals, &config, repository, &rev).await,
    }
}

fn resolve_globals(
    global: GlobalOptsInput,
    repository: Option<&str>,
) -> Result<(GlobalOpts, Config)> {
    let config = config::resolve(&global, repository)?;
    let globals = GlobalOpts::resolve(global, &config);
    Ok((globals, config))
}

async fn check_auth(globals: &GlobalOpts, config: &Config) -> Result<()> {
    auth::resolve_token(globals.gh_askpass.as_deref(), config).await?;
    println!("ok");
    Ok(())
}

async fn print_rev(
    globals: &GlobalOpts,
    _config: &Config,
    repository: Option<String>,
    rev: &str,
) -> Result<()> {
    let GlobalOpts {
        remote,
        upstream_remote,
        verbose: _,
        quiet: _,
        log_level: _,
        gh_askpass: _,
        askpass_timeout_secs: _,
    } = globals;
    let jj = JjCli::new(repository).await?;
    let remote = jj.resolve_default_remote(remote).await?;
    let upstream_remote = crate::gh::remote::resolved_upstream_remote(upstream_remote);

    let CommitInfo {
        change_id,
        commit_id,
        description,
        bookmarks,
    } = jj.resolve_rev(rev).await?;
    let ancestor = jj.stacked_ancestor_bookmark(rev).await?;
    let title_revset = jj::title_base_revset(rev, ancestor.as_deref().unwrap_or("trunk()"));
    let default_title = jj.first_commit_description(&title_revset).await?;

    let origin_url = jj.remote_url(&remote)?;
    let upstream_url = jj.remote_url(upstream_remote)?;
    let default_branch = jj.trunk_branch().await?;
    let default_branch_sha = match &default_branch {
        Some(branch) => jj.remote_bookmark_sha(branch, &remote).await?,
        None => None,
    };

    println!("rev: {rev}");
    println!("change_id: {change_id}");
    println!("commit_id: {commit_id}");
    println!("bookmarks: {bookmarks:?}");
    println!("description: {description:?}");
    println!("ancestor_bookmark: {ancestor:?}");
    println!("title_revset: {title_revset}");
    println!("default_title: {default_title:?}");
    println!("origin_url: {origin_url:?}");
    println!("upstream_url: {upstream_url:?}");
    println!("default_branch_on_origin: {default_branch:?}");
    println!("default_branch_sha: {default_branch_sha:?}");
    if let Some(url) = &origin_url {
        match parse_owner_repo(url) {
            Ok((owner, repo)) => println!("parsed_origin: ({owner}, {repo})"),
            Err(e) => println!("parsed_origin: error: {e}"),
        }
    }
    Ok(())
}

async fn print_pr_lookup(
    globals: &GlobalOpts,
    config: &Config,
    repository: Option<String>,
    rev: &str,
) -> Result<()> {
    let GlobalOpts {
        remote,
        upstream_remote,
        verbose: _,
        quiet: _,
        log_level: _,
        gh_askpass: _,
        askpass_timeout_secs: _,
    } = globals;
    let jj = JjCli::new(repository).await?;
    let remote = jj.resolve_default_remote(remote).await?;
    let upstream_remote = crate::gh::remote::resolved_upstream_remote(upstream_remote);
    let token = auth::resolve_token(globals.gh_askpass.as_deref(), config).await?;
    let gh = OctocrabGh::new(&token)?;

    let lookup = pr_lookup::resolve_pr_for_rev(&jj, &gh, &remote, upstream_remote, rev).await?;
    let base = gh
        .lookup_base(
            &lookup.target.owner,
            &lookup.target.repo,
            &lookup.default_base,
        )
        .await?;

    println!("rev: {rev}");
    println!("branch: {}", lookup.branch);
    println!("target: {:#?}", lookup.target);
    println!("head_spec: {}", lookup.head_spec);
    println!("default_base: {}", lookup.default_base);
    println!("base_branch_exists: {}", base.branch_exists);
    println!("base_repo_node_id: {}", base.repo_node_id);
    println!("existing_open_pr: {:#?}", lookup.summary);
    Ok(())
}
