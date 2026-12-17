//! `octocrab`-backed [`Gh`] implementation.

use crate::{
    config::AutoMergeMethod,
    gh::{
        AutoMergeHeadMismatch, BaseLookup, CreatePrRequest, Gh, Label, PrCreated, PrDetails,
        PrSummary, PullRequestStack, Reviewer, UpdatePr, WorkflowJob, WorkflowRun,
        WorkflowRunConclusion, WorkflowRunStatus,
        queries::{
            ConvertToDraftInternal, ConvertToDraftResponseData, ConvertToDraftVariables,
            CreatePrInternal, CreatePrResponseData, CreatePrVariables, DisableAutoMergeInternal,
            DisableAutoMergeResponseData, DisableAutoMergeVariables, EnableAutoMergeInternal,
            EnableAutoMergeResponseData, EnableAutoMergeVariables, FindOpenPrInternal,
            FindOpenPrResponseData, FindOpenPrVariables, GetPrHeadOidInternal,
            GetPrHeadOidResponseData, GetPrHeadOidVariables, GetPrInternal,
            GetPrInternalRepositoryPullRequest, GetPrResponseData, GetPrVariables,
            LookupBaseInternal, LookupBaseResponseData, LookupBaseVariables,
            MarkReadyForReviewInternal, MarkReadyForReviewResponseData,
            MarkReadyForReviewVariables, PrHeadState, PrWithCiStatus, PrsWithCiStatusInternal,
            PrsWithCiStatusResponseData, PrsWithCiStatusVariables, PullRequestMergeMethod,
            PullRequestState, RemoveLabelsInternal, RemoveLabelsResponseData,
            RemoveLabelsVariables, RequestedReviewer, UpdatePrInternal, UpdatePrResponseData,
            UpdatePrVariables,
        },
    },
};
use anyhow::{Context, Result, anyhow};
use graphql_client::GraphQLQuery;
use octocrab::{FromResponse, Octocrab};
use secrecy::{ExposeSecret, SecretString};
use std::collections::HashSet;

/// Production [`Gh`] impl wrapping an authenticated `octocrab` client.
pub struct OctocrabGh {
    octo: Octocrab,
}

impl OctocrabGh {
    /// Construct a new client. Sets a `jj-gh/<version>` User-Agent.
    ///
    /// # Errors
    ///
    /// Propagates octocrab builder errors.
    pub fn new(token: &SecretString) -> Result<Self> {
        let octo = Octocrab::builder()
            .personal_token(token.expose_secret().to_string())
            .add_header(
                http::header::USER_AGENT,
                format!("jj-gh/{}", env!("CARGO_PKG_VERSION")),
            )
            .build()
            .context("could not build octocrab client")?;
        Ok(Self { octo })
    }
}

impl Gh for OctocrabGh {
    async fn find_open_pr(
        &self,
        owner: &str,
        repo: &str,
        head_spec: &str,
    ) -> Result<Option<PrSummary>> {
        let _status = crate::ui::status::push("Checking for existing PR");
        let (head_owner, head_branch) = head_spec
            .split_once(':')
            .ok_or_else(|| anyhow!("head_spec `{head_spec}` missing owner:branch"))?;
        let vars = FindOpenPrVariables {
            owner: owner.to_string(),
            name: repo.to_string(),
            head_ref_name: head_branch.to_string(),
        };
        let body = FindOpenPrInternal::build_query(vars);
        let data = self
            .octo
            .graphql::<FindOpenPrResponseData>(&body)
            .await
            .map_err(humanize)
            .with_context(|| format!("listing PRs for {owner}/{repo} head={head_spec}"))?;
        let nodes = data
            .repository
            .and_then(|r| r.pull_requests.nodes)
            .unwrap_or_default();
        let Some(pr) = nodes.into_iter().flatten().find(|p| {
            p.head_repository
                .as_ref()
                .is_some_and(|hr| hr.owner.login == head_owner)
        }) else {
            return Ok(None);
        };
        let state = match pr.state {
            PullRequestState::OPEN => "open",
            PullRequestState::CLOSED => "closed",
            PullRequestState::MERGED => "merged",
            PullRequestState::Other(_) => "unknown",
        };
        Ok(Some(PrSummary {
            number: u64::try_from(pr.number).context("PR number out of range")?,
            html_url: pr.url,
            title: pr.title,
            state: state.to_string(),
        }))
    }

    async fn lookup_base(&self, owner: &str, repo: &str, branch: &str) -> Result<BaseLookup> {
        let _status = crate::ui::status::push("Verifying base branch on GitHub");
        let vars = LookupBaseVariables {
            owner: owner.to_string(),
            name: repo.to_string(),
            branch_qualified_name: format!("refs/heads/{branch}"),
        };
        let body = LookupBaseInternal::build_query(vars);
        let data = self
            .octo
            .graphql::<LookupBaseResponseData>(&body)
            .await
            .map_err(humanize)
            .with_context(|| format!("looking up {owner}/{repo} base={branch}"))?;
        let repo_data = data
            .repository
            .ok_or_else(|| anyhow!("repository {owner}/{repo} not found"))?;
        Ok(BaseLookup {
            repo_node_id: repo_data.id,
            branch_exists: repo_data.ref_.is_some(),
        })
    }

    async fn create_pr(&self, req: CreatePrRequest) -> Result<PrCreated> {
        let _status = crate::ui::status::push("Creating pull request");
        let vars = CreatePrVariables {
            repo_id: req.repo_node_id,
            title: req.title,
            body: req.body,
            head_ref_name: req.head,
            base_ref_name: req.base,
            draft: req.draft,
        };
        let body = CreatePrInternal::build_query(vars);
        let data = self
            .octo
            .graphql::<CreatePrResponseData>(&body)
            .await
            .map_err(humanize)
            .context("creating PR")?;
        let pr = data
            .create_pull_request
            .and_then(|p| p.pull_request)
            .ok_or_else(|| anyhow!("createPullRequest returned no pull request"))?;
        Ok(PrCreated {
            number: u64::try_from(pr.number).context("PR number out of range")?,
            html_url: pr.url,
            node_id: pr.id,
            head_sha: pr.head_ref_oid,
            base_has_merge_queue: pr.merge_queue.is_some(),
        })
    }

    async fn add_reviewers(
        &self,
        owner: &str,
        repo: &str,
        pr: u64,
        reviewers: Vec<Reviewer>,
    ) -> Result<()> {
        let _status = crate::ui::status::push("Adding reviewers");
        if reviewers.is_empty() {
            return Ok(());
        }
        let (users, teams) = split_users_and_teams(&reviewers);
        self.octo
            .pulls(owner, repo)
            .request_reviews(pr, users, teams)
            .await
            .map_err(humanize)
            .with_context(|| format!("requesting reviews on {owner}/{repo}#{pr}"))?;
        Ok(())
    }

    async fn remove_reviewers(
        &self,
        owner: &str,
        repo: &str,
        pr: u64,
        reviewers: Vec<Reviewer>,
    ) -> Result<()> {
        let _status = crate::ui::status::push("Removing reviewers");
        if reviewers.is_empty() {
            return Ok(());
        }
        let (users, teams) = split_users_and_teams(&reviewers);
        self.octo
            .pulls(owner, repo)
            .remove_requested_reviewers(pr, users, teams)
            .await
            .map_err(humanize)
            .with_context(|| format!("removing review requests on {owner}/{repo}#{pr}"))?;
        Ok(())
    }

    async fn add_labels(
        &self,
        owner: &str,
        repo: &str,
        pr_num: u64,
        labels: &[String],
    ) -> Result<()> {
        let _status = crate::ui::status::push("Adding labels");
        if labels.is_empty() {
            return Ok(());
        }
        self.octo
            .issues(owner, repo)
            .add_labels(pr_num, labels)
            .await
            .map_err(humanize)
            .with_context(|| format!("adding labels to {owner}/{repo}#{pr_num}"))?;
        Ok(())
    }

    async fn remove_labels(&self, pr_node_id: &str, label_node_ids: &[String]) -> Result<()> {
        let _status = crate::ui::status::push("Removing labels");
        if label_node_ids.is_empty() {
            return Ok(());
        }
        let vars = RemoveLabelsVariables {
            pr_id: pr_node_id.to_string(),
            label_ids: label_node_ids.to_vec(),
        };
        let query = RemoveLabelsInternal::build_query(vars);
        self.octo
            .graphql::<RemoveLabelsResponseData>(&query)
            .await
            .map_err(humanize)
            .context("removing labels from PR")?;
        Ok(())
    }

    async fn update_pr(&self, req: UpdatePr) -> Result<()> {
        let _status = crate::ui::status::push("Updating pull request");
        if req.is_noop() {
            return Ok(());
        }
        let UpdatePr {
            pr_node_id,
            title,
            body,
            base_ref_name,
        } = req;
        let vars = UpdatePrVariables {
            pr_id: pr_node_id,
            title,
            body,
            base_ref_name,
        };
        let query = UpdatePrInternal::build_query(vars);
        self.octo
            .graphql::<UpdatePrResponseData>(&query)
            .await
            .map_err(humanize)
            .context("updating PR")?;
        Ok(())
    }

    async fn set_draft(&self, pr_node_id: &str, draft: bool) -> Result<()> {
        let _status = crate::ui::status::push("Updating draft state");
        if draft {
            let vars = ConvertToDraftVariables {
                pr_id: pr_node_id.to_string(),
            };
            let body = ConvertToDraftInternal::build_query(vars);
            self.octo
                .graphql::<ConvertToDraftResponseData>(&body)
                .await
                .map_err(humanize)
                .context("converting PR to draft")?;
        } else {
            let vars = MarkReadyForReviewVariables {
                pr_id: pr_node_id.to_string(),
            };
            let body = MarkReadyForReviewInternal::build_query(vars);
            self.octo
                .graphql::<MarkReadyForReviewResponseData>(&body)
                .await
                .map_err(humanize)
                .context("marking PR ready for review")?;
        }
        Ok(())
    }

    async fn disable_auto_merge(&self, pr_node_id: &str, include_stack: bool) -> Result<()> {
        let _status = crate::ui::status::push("Disabling auto-merge");
        let vars = DisableAutoMergeVariables {
            pr_id: pr_node_id.to_string(),
            include_stack,
        };
        let body = DisableAutoMergeInternal::build_query(vars);
        self.octo
            .graphql::<DisableAutoMergeResponseData>(&body)
            .await
            .map_err(humanize)
            .context("disabling auto-merge")?;
        Ok(())
    }

    async fn get_pr(&self, owner: &str, repo: &str, number: u64) -> Result<PrDetails> {
        let _status = crate::ui::status::push(format!("Fetching PR #{number}"));
        let vars = GetPrVariables {
            owner: owner.to_string(),
            name: repo.to_string(),
            number: i64::try_from(number).context("PR number out of range")?,
        };
        let body = GetPrInternal::build_query(vars);
        let data = self
            .octo
            .graphql::<GetPrResponseData>(&body)
            .await
            .map_err(humanize)
            .with_context(|| format!("fetching PR #{number} on {owner}/{repo}"))?;
        let pr = data
            .repository
            .and_then(|r| r.pull_request)
            .ok_or_else(|| anyhow!("PR #{number} not found on {owner}/{repo}"))?;
        pr_details_from_graphql(pr)
    }

    async fn get_pr_diff(&self, owner: &str, repo: &str, number: u64) -> Result<String> {
        let _status = crate::ui::status::push(format!("Fetching diff for PR #{number}"));
        self.octo
            .pulls(owner, repo)
            .get_diff(number)
            .await
            .map_err(humanize)
            .with_context(|| format!("fetching diff for {owner}/{repo}#{number}"))
    }

    async fn enable_auto_merge(
        &self,
        pr_node_id: &str,
        method: AutoMergeMethod,
        include_stack: bool,
        expected_head_oid: Option<&str>,
    ) -> Result<()> {
        let _status = crate::ui::status::push("Enabling auto-merge");
        let vars = EnableAutoMergeVariables {
            pr_id: pr_node_id.to_string(),
            method: to_graphql_method(method),
            include_stack,
            expected_head_oid: expected_head_oid.map(str::to_string),
        };
        let body = EnableAutoMergeInternal::build_query(vars);
        match self
            .octo
            .graphql::<EnableAutoMergeResponseData>(&body)
            .await
        {
            Ok(_) => Ok(()),
            Err(err) => Err(map_auto_merge_error(err, expected_head_oid, || {
                fetch_pr_head_state(&self.octo, pr_node_id)
            })
            .await),
        }
    }

    async fn list_workflow_runs_for_sha(
        &self,
        owner: &str,
        repo: &str,
        sha: &str,
    ) -> Result<Vec<WorkflowRun>> {
        let _status = crate::ui::status::push("Listing workflow runs");
        let page = self
            .octo
            .workflows(owner, repo)
            .list_all_runs()
            .head_sha(sha.to_string())
            .per_page(255)
            .send()
            .await
            .map_err(humanize)
            .with_context(|| format!("listing workflow runs for {owner}/{repo} sha={sha}"))?;
        Ok(page.items.iter().map(map_workflow_run).collect())
    }

    async fn list_jobs_for_run(
        &self,
        owner: &str,
        repo: &str,
        run_id: u64,
    ) -> Result<Vec<WorkflowJob>> {
        let _status = crate::ui::status::push("Listing workflow jobs");
        // Octocrab has a typed jobs API, but its `workflows::Conclusion` enum
        // lacks `stale`/`startup_failure` and has no catch-all, so GitHub
        // responses containing those conclusions fail to deserialize. Use a
        // raw GET with a lenient private model instead.
        let route = format!("/repos/{owner}/{repo}/actions/runs/{run_id}/jobs");
        let mut jobs = Vec::<WorkflowJob>::new();
        for page in 1.. {
            let params = ListJobsParams {
                filter: "latest",
                per_page: JOBS_PER_PAGE,
                page,
            };
            let batch = self
                .octo
                .get::<JobsPage, _, _>(&route, Some(&params))
                .await
                .map_err(humanize)
                .with_context(|| format!("listing jobs for workflow run {run_id}"))?;
            if batch.jobs.is_empty() {
                break;
            }
            jobs.extend(batch.jobs.iter().map(map_workflow_job));
            if jobs.len() as u64 >= batch.total_count {
                break;
            }
        }
        Ok(jobs)
    }

    async fn cancel_workflow_run(&self, owner: &str, repo: &str, run_id: u64) -> Result<()> {
        let _status = crate::ui::status::push("Cancelling workflow run");
        self.octo
            .actions()
            .cancel_workflow_run(owner, repo, run_id.into())
            .await
            .map_err(humanize)
            .with_context(|| format!("cancelling workflow run {run_id} on {owner}/{repo}"))?;
        Ok(())
    }

    async fn rerun_workflow_run(&self, owner: &str, repo: &str, run_id: u64) -> Result<()> {
        let _status = crate::ui::status::push("Restarting workflow run");
        post_action_run(&self.octo, owner, repo, run_id, "rerun").await
    }

    async fn rerun_failed_jobs(&self, owner: &str, repo: &str, run_id: u64) -> Result<()> {
        let _status = crate::ui::status::push("Retrying failed jobs");
        post_action_run(&self.octo, owner, repo, run_id, "rerun-failed-jobs").await
    }

    async fn local_pulls(
        &self,
        owner: &str,
        repo: &str,
        head_owner: &str,
        branches: &[String],
    ) -> Result<Vec<PrWithCiStatus>> {
        let _status = crate::ui::status::push("Searching PRs");
        if branches.is_empty() {
            return Ok(Vec::new());
        }

        let mut out = Vec::<PrWithCiStatus>::new();
        let mut seen = HashSet::<u64>::new();
        for search_query in build_search_queries(owner, repo, branches) {
            let vars = PrsWithCiStatusVariables {
                query: search_query,
            };
            let body = PrsWithCiStatusInternal::build_query(vars);
            let batch = Into::<Vec<PrWithCiStatus>>::into(
                self.octo
                    .graphql::<PrsWithCiStatusResponseData>(&body)
                    .await
                    .map_err(humanize)
                    .context("fetching local PRs")?,
            );
            for pr in batch {
                if is_local_pull(&pr, head_owner) && seen.insert(pr.number) {
                    out.push(pr);
                }
            }
        }
        Ok(out)
    }

    async fn create_stack(
        &self,
        owner: &str,
        repo: &str,
        pr_numbers: &[u64],
    ) -> Result<PullRequestStack> {
        let _status = crate::ui::status::push("Creating stack");
        let route = format!("/repos/{owner}/{repo}/stacks");
        let body = serde_json::json!({ "pull_requests": pr_numbers });
        self.octo
            .post::<_, PullRequestStack>(&route, Some(&body))
            .await
            .map_err(humanize)
            .with_context(|| format!("creating stack in {owner}/{repo}"))
    }

    async fn append_to_stack(
        &self,
        owner: &str,
        repo: &str,
        stack_number: u64,
        pr_numbers: &[u64],
    ) -> Result<PullRequestStack> {
        let _status = crate::ui::status::push("Adding PRs to stack");
        let route = format!("/repos/{owner}/{repo}/stacks/{stack_number}/add");
        let body = serde_json::json!({ "pull_requests": pr_numbers });
        self.octo
            .post::<_, PullRequestStack>(&route, Some(&body))
            .await
            .map_err(humanize)
            .with_context(|| format!("adding PRs to stack #{stack_number} in {owner}/{repo}"))
    }

    async fn unstack_prs(
        &self,
        owner: &str,
        repo: &str,
        stack_number: u64,
    ) -> Result<Option<PullRequestStack>> {
        let _status = crate::ui::status::push("Unstacking PRs");
        let route = format!("/repos/{owner}/{repo}/stacks/{stack_number}/unstack");
        let uri = http::Uri::try_from(route.as_str())
            .with_context(|| format!("building URI for {route}"))?;
        let response = self
            .octo
            ._post(uri, None::<&()>)
            .await
            .map_err(humanize)
            .with_context(|| format!("POST {route}"))?;
        let response = octocrab::map_github_error(response)
            .await
            .map_err(humanize)
            .with_context(|| format!("POST {route}"))?;
        // `http::Response::status`, not a process spawn.
        // ast-grep-ignore: no-direct-process-spawn
        if response.status() == http::StatusCode::NO_CONTENT {
            return Ok(None);
        }
        let stack = PullRequestStack::from_response(response)
            .await
            .map_err(humanize)
            .with_context(|| format!("reading unstack result for stack #{stack_number}"))?;
        Ok(Some(stack))
    }

    async fn list_stacks(&self, owner: &str, repo: &str) -> Result<Vec<PullRequestStack>> {
        let _status = crate::ui::status::push("Loading existing stacks");
        let route = format!("/repos/{owner}/{repo}/stacks");
        self.octo
            .get::<Vec<PullRequestStack>, _, _>(&route, None::<&()>)
            .await
            .map_err(humanize)
            .with_context(|| format!("listing stacks in {owner}/{repo}"))
    }

    async fn get_stack(&self, owner: &str, repo: &str, number: u64) -> Result<PullRequestStack> {
        let _status = crate::ui::status::push(format!("Loading stack #{number}"));
        let route = format!("/repos/{owner}/{repo}/stacks/{number}");
        self.octo
            .get::<PullRequestStack, _, _>(&route, None::<&()>)
            .await
            .map_err(humanize)
            .with_context(|| format!("fetching stack #{number} in {owner}/{repo}"))
    }
}

fn pr_details_from_graphql(pr: GetPrInternalRepositoryPullRequest) -> Result<PrDetails> {
    let GetPrInternalRepositoryPullRequest {
        id,
        number,
        title,
        url,
        head_ref_name,
        base_ref_name,
        head_ref_oid,
        base_ref_oid,
        merge_queue,
        head_repository,
        labels,
        is_draft,
        auto_merge_request,
        stack_auto_merge_request,
        review_requests,
        body,
        stack,
        stack_entry,
    } = pr;

    let (head_user_login, head_repo_name) = match head_repository {
        Some(hr) => (Some(hr.owner.login), Some(hr.name)),
        None => (None, None),
    };
    let (stack_number, stack_base_ref) = match stack {
        Some(stack) => (
            Some(u64::try_from(stack.number).context("stack number out of range")?),
            Some(stack.base_ref_name),
        ),
        None => (None, None),
    };
    let stack_position = stack_entry
        .map(|entry| u64::try_from(entry.position))
        .transpose()
        .context("stack position out of range")?;

    Ok(PrDetails {
        number: u64::try_from(number).context("PR number out of range")?,
        title,
        is_draft,
        html_url: url,
        head_ref: head_ref_name,
        base_ref: base_ref_name,
        head_sha: head_ref_oid,
        base_sha: base_ref_oid,
        head_user_login,
        head_repo_name,
        graphql_node_id: id,
        base_has_merge_queue: merge_queue.is_some(),
        stack_number,
        stack_base_ref,
        stack_position,
        body,
        labels: labels
            .and_then(|labels| labels.nodes)
            .map_or_default(|nodes| {
                nodes
                    .into_iter()
                    .flatten()
                    .map(|label| Label {
                        name: label.name,
                        node_id: label.id,
                    })
                    .collect::<Vec<Label>>()
            }),
        auto_merge_request: auto_merge_request.map(TryInto::try_into).transpose()?,
        stack_auto_merge_request: stack_auto_merge_request
            .map(TryInto::try_into)
            .transpose()?,
        reviewers: review_requests
            .and_then(|requests| requests.nodes)
            .map_or_default(|nodes| {
                nodes
                    .into_iter()
                    .flatten()
                    .filter_map(|node| node.requested_reviewer)
                    .filter_map(|node| {
                        let slug = match node {
                            RequestedReviewer::User(user) => user.login,
                            RequestedReviewer::Bot(clanker) => clanker.login,
                            RequestedReviewer::Mannequin(mannequin) => mannequin.login,
                            RequestedReviewer::Team(team) => team.combined_slug,
                            RequestedReviewer::EnterpriseTeam(team) => team.combined_slug,
                        };
                        Reviewer::parse(&slug)
                            .inspect_err(|e| {
                                log::warn!("dropping unparseable reviewer `{slug}`: {e}");
                            })
                            .ok()
                    })
                    .collect()
            }),
    })
}

fn is_local_pull(pr: &PrWithCiStatus, head_owner: &str) -> bool {
    pr.head_owner.as_deref() == Some(head_owner)
}

/// Split reviewers into `(user_logins, team_names)` as the REST review-request
/// endpoint expects (team names without their org prefix).
fn split_users_and_teams(reviewers: &[Reviewer]) -> (Vec<String>, Vec<String>) {
    let (teams, users) = reviewers
        .iter()
        .partition::<Vec<&Reviewer>, _>(|r| r.team_name().is_some());
    let user_logins = users.into_iter().map(|r| r.slug().to_string()).collect();
    let team_names = teams
        .into_iter()
        .filter_map(|r| r.team_name().map(str::to_string))
        .collect();
    (user_logins, team_names)
}

fn to_graphql_method(m: AutoMergeMethod) -> PullRequestMergeMethod {
    match m {
        AutoMergeMethod::Merge => PullRequestMergeMethod::MERGE,
        AutoMergeMethod::Squash => PullRequestMergeMethod::SQUASH,
        AutoMergeMethod::Rebase => PullRequestMergeMethod::REBASE,
    }
}

/// GitHub's search query string limit is documented as 256 chars for some
/// endpoints but issue/PR search tolerates more in practice. We cap well
/// below the worst-case so a single oversized branch name can't break a
/// whole batch.
const MAX_SEARCH_QUERY_LEN: usize = 900;

/// Split `branches` into one or more search query strings of the form
/// `repo:owner/repo is:pr is:open head:b1 head:b2 ...`, each under
/// [`MAX_SEARCH_QUERY_LEN`].
fn build_search_queries(owner: &str, repo: &str, branches: &[String]) -> Vec<String> {
    let prefix = format!("repo:{owner}/{repo} is:pr is:open");
    let mut queries = Vec::new();
    let mut current = prefix.clone();
    for branch in branches {
        let addition = format!(" head:{branch}");
        if current.len() + addition.len() > MAX_SEARCH_QUERY_LEN && current != prefix {
            queries.push(std::mem::replace(&mut current, prefix.clone()));
        }
        current.push_str(&addition);
    }
    if current != prefix {
        queries.push(current);
    }
    queries
}

/// POST to an endpoint that answers `204 No Content`.
///
/// Octocrab's typed `post` always deserializes the response body, so an empty
/// one fails with `JSON Error in .: EOF while parsing a value` even though the
/// call succeeded. Routing through `_post` lets us check the status and ignore
/// the body, while still reusing `map_github_error` for consistent errors.
async fn post_no_content<B: serde::Serialize + ?Sized>(
    octo: &Octocrab,
    route: &str,
    body: Option<&B>,
) -> Result<()> {
    let uri = http::Uri::try_from(route).with_context(|| format!("building URI for {route}"))?;
    let response = octo
        ._post(uri, body)
        .await
        .map_err(humanize)
        .with_context(|| format!("POST {route}"))?;
    octocrab::map_github_error(response)
        .await
        .map_err(humanize)
        .with_context(|| format!("POST {route}"))?;
    Ok(())
}

/// POST to a workflow-run action endpoint (`rerun` or `rerun-failed-jobs`).
/// Octocrab has no typed wrapper for these.
async fn post_action_run(
    octo: &Octocrab,
    owner: &str,
    repo: &str,
    run_id: u64,
    action: &str,
) -> Result<()> {
    let route = format!("/repos/{owner}/{repo}/actions/runs/{run_id}/{action}");
    post_no_content(octo, &route, None::<&()>).await
}

const JOBS_PER_PAGE: u8 = 100;

#[derive(serde::Serialize)]
struct ListJobsParams {
    filter: &'static str,
    per_page: u8,
    page: u32,
}

#[derive(serde::Deserialize)]
struct JobsPage {
    total_count: u64,
    jobs: Vec<RawJob>,
}

#[derive(serde::Deserialize)]
struct RawJob {
    id: u64,
    conclusion: Option<String>,
}

fn map_run_status(status: &str) -> WorkflowRunStatus {
    match status {
        "queued" => WorkflowRunStatus::Queued,
        "in_progress" => WorkflowRunStatus::InProgress,
        "completed" => WorkflowRunStatus::Completed,
        _ => WorkflowRunStatus::Other,
    }
}

fn map_run_conclusion(conclusion: &str) -> WorkflowRunConclusion {
    match conclusion {
        "success" => WorkflowRunConclusion::Success,
        "failure" => WorkflowRunConclusion::Failure,
        "cancelled" => WorkflowRunConclusion::Cancelled,
        "timed_out" => WorkflowRunConclusion::TimedOut,
        "action_required" => WorkflowRunConclusion::ActionRequired,
        "skipped" => WorkflowRunConclusion::Skipped,
        "neutral" => WorkflowRunConclusion::Neutral,
        "startup_failure" => WorkflowRunConclusion::StartupFailure,
        _ => WorkflowRunConclusion::Other,
    }
}

fn map_workflow_run(r: &octocrab::models::workflows::Run) -> WorkflowRun {
    WorkflowRun {
        id: r.id.into_inner(),
        status: map_run_status(&r.status),
        conclusion: r.conclusion.as_deref().map(map_run_conclusion),
    }
}

fn map_workflow_job(j: &RawJob) -> WorkflowJob {
    WorkflowJob {
        id: j.id,
        conclusion: j.conclusion.as_deref().map(map_run_conclusion),
    }
}

/// Map an `octocrab::Error` into an `anyhow::Error` with a human-friendly message
/// for common GitHub error codes.
fn humanize(e: octocrab::Error) -> anyhow::Error {
    let octocrab::Error::GitHub { source, .. } = &e else {
        return e.into();
    };
    let status = source.status_code.as_u16();
    let message = source.message.trim();
    match status {
        401 => anyhow!(
            "GitHub rejected the token (401). Refresh your `gh_askpass` output or generate a new PAT. See README \"GitHub token permissions\" for required scopes."
        ),
        403 => anyhow!(
            "GitHub denied the request (403): {message}. Check the token's permissions (see README \"GitHub token permissions\") and whether you've hit the API rate limit."
        ),
        422 => anyhow!(
            "GitHub rejected the request (422): {message}. Common causes: the head branch is not pushed, there are no commits between head and base, or a PR already exists."
        ),
        _ => anyhow!("GitHub error ({status}): {message}"),
    }
}

async fn fetch_pr_head_state(octo: &Octocrab, pr_node_id: &str) -> Result<Option<PrHeadState>> {
    let vars = GetPrHeadOidVariables {
        pr_id: pr_node_id.to_string(),
    };
    let body = GetPrHeadOidInternal::build_query(vars);
    let data = octo
        .graphql::<GetPrHeadOidResponseData>(&body)
        .await
        .map_err(humanize)
        .context("checking current PR head commit")?;
    Ok(Option::<PrHeadState>::from(data))
}

/// Returns `true` when `e` is a GraphQL resolver error from the
/// `enablePullRequestAutoMerge` mutation (as opposed to transport/HTTP errors
/// or document/variable validation errors which carry no `path`).
fn is_enable_auto_merge_graphql_error(e: &octocrab::Error) -> bool {
    let octocrab::Error::Graphql { source, .. } = e else {
        return false;
    };
    source.0.iter().any(|err| {
        err.path.as_ref().is_some_and(|path| {
            matches!(
                path.first(),
                Some(octocrab::GraphqlPathSegment::Path(field))
                    if field == "enablePullRequestAutoMerge"
            )
        })
    })
}

/// Map errors from `enablePullRequestAutoMerge`, translating
/// `expectedHeadOid` mismatches into an actionable [`AutoMergeHeadMismatch`].
///
/// GitHub's GraphQL API reports business-rule rejections of
/// `enablePullRequestAutoMerge` with generic `type: "UNPROCESSABLE"` and
/// prose-only messages (no machine-readable subcode, and `octocrab` only
/// deserializes standard GraphQL error fields). Rather than matching error
/// strings, we re-read the PR's live `headRefOid` and `state` by node ID when
/// the mutation fails and `expected_head_oid` was supplied.
async fn map_auto_merge_error<F, Fut>(
    err: octocrab::Error,
    expected_head_oid: Option<&str>,
    fetch_head_state: F,
) -> anyhow::Error
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Option<PrHeadState>>>,
{
    if let Some(expected_head_oid) = expected_head_oid
        && is_enable_auto_merge_graphql_error(&err)
    {
        match fetch_head_state().await {
            Ok(Some(state))
                if state.is_open && !state.head_oid.eq_ignore_ascii_case(expected_head_oid) =>
            {
                log::debug!(
                    "enablePullRequestAutoMerge failed ({err}) and PR head moved from \
                     {expected_head_oid} to {}",
                    state.head_oid
                );
                return AutoMergeHeadMismatch {
                    expected_head_oid: expected_head_oid.to_string(),
                }
                .into();
            }
            Ok(_) => {}
            Err(check_err) => {
                log::debug!(
                    "could not re-check PR head OID after enablePullRequestAutoMerge error: \
                     {check_err:#}"
                );
            }
        }
    }
    humanize(err).context("enabling auto-merge")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    fn pr_with_owner(owner: Option<&str>) -> PrWithCiStatus {
        PrWithCiStatus {
            id: "id".into(),
            number: 1,
            url: "https://github.com/o/r/pull/1".into(),
            title: "title".into(),
            head_ref_name: "master".into(),
            head_owner: owner.map(str::to_string),
            head_sha: "sha".into(),
            base_ref_name: "master".into(),
            is_draft: false,
            merged: false,
            is_in_merge_queue: false,
            ci_status: crate::gh::CiStatus::None,
            check_counts: crate::gh::CheckCounts::default(),
            auto_merge_enabled: false,
        }
    }

    #[test]
    fn local_pull_requires_matching_head_owner() {
        assert!(is_local_pull(&pr_with_owner(Some("local")), "local"));
        assert!(!is_local_pull(&pr_with_owner(Some("fork")), "local"));
        assert!(!is_local_pull(&pr_with_owner(None), "local"));
    }

    #[test]
    fn empty_branches_produces_no_queries() {
        assert_eq!(build_search_queries("o", "r", &[]), [] as [String; 0]);
    }

    #[test]
    fn single_query_when_under_limit() {
        let qs = build_search_queries("o", "r", &["a".into(), "b".into()]);
        assert_eq!(qs, vec!["repo:o/r is:pr is:open head:a head:b".to_string()]);
    }

    #[test]
    fn splits_into_batches_when_over_limit() {
        let long = "x".repeat(200);
        let branches = (0..10)
            .map(|i| format!("{long}-{i}"))
            .collect::<Vec<String>>();
        let qs = build_search_queries("o", "r", &branches);
        assert!(qs.len() >= 2, "expected multiple batches, got {qs:?}");
        for q in &qs {
            assert!(q.len() <= MAX_SEARCH_QUERY_LEN, "batch too long: {q}");
            assert!(q.starts_with("repo:o/r is:pr is:open"));
        }
    }

    #[test]
    fn parse_stack_response_parses_full_response() {
        let json = serde_json::json!({
            "number": 7,
            "pull_requests": [
                {
                    "number": 101,
                    "state": "MERGED",
                    "merged_at": "2026-11-20T12:00:00Z"
                },
                {
                    "number": 102,
                    "state": "OPEN",
                    "merged_at": null
                }
            ]
        });
        let stack = serde_json::from_value::<PullRequestStack>(json).unwrap();
        assert_eq!(stack.number, 7);
        assert_eq!(stack.pull_requests.len(), 2);
        assert_eq!(stack.pull_requests[0].number, 101);
        assert_eq!(stack.pull_requests[1].number, 102);
    }

    #[test]
    fn parse_stack_response_handles_empty_pull_requests() {
        let json = serde_json::json!({
            "number": 1,
            "pull_requests": []
        });
        let stack = serde_json::from_value::<PullRequestStack>(json).unwrap();
        assert_eq!(stack.pull_requests, vec![]);
    }

    #[test]
    fn parse_stack_response_errors_on_missing_fields() {
        let json = serde_json::json!({
            "pull_requests": []
        });
        let result = serde_json::from_value::<PullRequestStack>(json);
        assert!(result.is_err());
    }

    #[test]
    fn jobs_page_tolerates_unknown_conclusions() {
        // GitHub emits job conclusions like `stale` that octocrab's typed
        // model cannot deserialize; our lenient model must map them to
        // `Other` instead of failing the whole response.
        let json = serde_json::json!({
            "total_count": 2,
            "jobs": [
                {
                    "id": 1,
                    "status": "completed",
                    "conclusion": "stale",
                    "workflow_name": null
                },
                {
                    "id": 2,
                    "status": "in_progress",
                    "conclusion": null
                }
            ]
        });
        let page = serde_json::from_value::<JobsPage>(json).unwrap();
        assert_eq!(page.total_count, 2);
        let jobs = page.jobs.iter().map(map_workflow_job).collect::<Vec<_>>();
        assert_eq!(jobs[0].id, 1);
        assert_eq!(jobs[0].conclusion, Some(WorkflowRunConclusion::Other));
        assert_eq!(jobs[1].id, 2);
        assert_eq!(jobs[1].conclusion, None);
    }

    fn graphql_error(message: &str, path: Option<&str>) -> octocrab::Error {
        octocrab::Error::Graphql {
            source: vec![octocrab::GraphqlError {
                message: message.into(),
                locations: None,
                path: path.map(|field| vec![octocrab::GraphqlPathSegment::Path(field.into())]),
                extensions: None,
            }]
            .into(),
            backtrace: std::backtrace::Backtrace::disabled(),
        }
    }

    #[tokio::test]
    async fn map_auto_merge_error_detects_head_mismatch_from_live_head_oid() {
        // Message wording is arbitrary; detection relies only on the live PR
        // `headRefOid` differing from `expected_head_oid`.
        let err = map_auto_merge_error(
            graphql_error(
                "arbitrary unprocessable message",
                Some("enablePullRequestAutoMerge"),
            ),
            Some("deadbeef"),
            || async {
                Ok(Some(PrHeadState {
                    head_oid: "cafebabe".into(),
                    is_open: true,
                }))
            },
        )
        .await;
        assert!(crate::gh::is_auto_merge_head_mismatch(&err));
        let msg = format!("{err:#}");
        assert!(msg.contains("deadbeef"), "msg: {msg}");
        assert!(msg.contains("changed"), "msg: {msg}");
        assert!(msg.contains("retry"), "msg: {msg}");
    }

    #[tokio::test]
    async fn map_auto_merge_error_preserves_error_when_head_oid_unchanged() {
        let err = map_auto_merge_error(
            graphql_error(
                "Pull request Auto merge is not allowed for this repository",
                Some("enablePullRequestAutoMerge"),
            ),
            Some("deadbeef"),
            || async {
                Ok(Some(PrHeadState {
                    head_oid: "DEADBEEF".into(),
                    is_open: true,
                }))
            },
        )
        .await;
        assert!(!crate::gh::is_auto_merge_head_mismatch(&err));
        let msg = format!("{err:#}");
        assert!(msg.contains("enabling auto-merge"), "msg: {msg}");
        assert!(
            msg.contains("Auto merge is not allowed for this repository"),
            "msg: {msg}"
        );
    }

    #[tokio::test]
    async fn map_auto_merge_error_preserves_error_when_pr_is_not_open() {
        let err = map_auto_merge_error(
            graphql_error(
                "Pull request is already merged",
                Some("enablePullRequestAutoMerge"),
            ),
            Some("deadbeef"),
            || async {
                Ok(Some(PrHeadState {
                    head_oid: "cafebabe".into(),
                    is_open: false,
                }))
            },
        )
        .await;
        assert!(!crate::gh::is_auto_merge_head_mismatch(&err));
        let msg = format!("{err:#}");
        assert!(msg.contains("Pull request is already merged"), "msg: {msg}");
    }

    #[tokio::test]
    async fn map_auto_merge_error_preserves_original_error_when_lookup_fails_or_missing() {
        let lookup_failed = map_auto_merge_error(
            graphql_error(
                "Pull request is in clean status",
                Some("enablePullRequestAutoMerge"),
            ),
            Some("deadbeef"),
            || async { Err(anyhow!("transient network failure")) },
        )
        .await;
        assert!(!crate::gh::is_auto_merge_head_mismatch(&lookup_failed));
        let msg = format!("{lookup_failed:#}");
        assert!(
            msg.contains("Pull request is in clean status"),
            "msg: {msg}"
        );

        let missing_node = map_auto_merge_error(
            graphql_error(
                "Could not resolve to a node",
                Some("enablePullRequestAutoMerge"),
            ),
            Some("deadbeef"),
            || async { Ok(None) },
        )
        .await;
        assert!(!crate::gh::is_auto_merge_head_mismatch(&missing_node));
        let msg = format!("{missing_node:#}");
        assert!(msg.contains("Could not resolve to a node"), "msg: {msg}");
    }

    #[tokio::test]
    async fn map_auto_merge_error_skips_lookup_when_oid_omitted_or_non_mutation_error() {
        let called = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&called);
        let omitted = map_auto_merge_error(
            graphql_error("some error", Some("enablePullRequestAutoMerge")),
            None,
            || async move {
                flag.store(true, Ordering::SeqCst);
                Ok(Some(PrHeadState {
                    head_oid: "cafebabe".into(),
                    is_open: true,
                }))
            },
        )
        .await;
        assert!(!called.load(Ordering::SeqCst));
        assert!(!crate::gh::is_auto_merge_head_mismatch(&omitted));
        assert!(format!("{omitted:#}").contains("enabling auto-merge"));

        let flag = Arc::clone(&called);
        let validation_error = map_auto_merge_error(
            graphql_error(
                "Variable $expectedHeadOid of type GitObjectID was provided invalid value",
                None,
            ),
            Some("not-a-sha"),
            || async move {
                flag.store(true, Ordering::SeqCst);
                Ok(Some(PrHeadState {
                    head_oid: "cafebabe".into(),
                    is_open: true,
                }))
            },
        )
        .await;
        assert!(!called.load(Ordering::SeqCst));
        assert!(!crate::gh::is_auto_merge_head_mismatch(&validation_error));
        assert!(
            format!("{validation_error:#}").contains(
                "Variable $expectedHeadOid of type GitObjectID was provided invalid value"
            )
        );

        let flag = Arc::clone(&called);
        let other_path_error = map_auto_merge_error(
            graphql_error("some other error", Some("otherMutation")),
            Some("deadbeef"),
            || async move {
                flag.store(true, Ordering::SeqCst);
                Ok(Some(PrHeadState {
                    head_oid: "cafebabe".into(),
                    is_open: true,
                }))
            },
        )
        .await;
        assert!(!called.load(Ordering::SeqCst));
        assert!(!crate::gh::is_auto_merge_head_mismatch(&other_path_error));

        let flag = Arc::clone(&called);
        let non_graphql_error = map_auto_merge_error(
            octocrab::Error::Other {
                source: Box::new(std::io::Error::other("network down")),
                backtrace: std::backtrace::Backtrace::disabled(),
            },
            Some("deadbeef"),
            || async move {
                flag.store(true, Ordering::SeqCst);
                Ok(Some(PrHeadState {
                    head_oid: "cafebabe".into(),
                    is_open: true,
                }))
            },
        )
        .await;
        assert!(!called.load(Ordering::SeqCst));
        assert!(!crate::gh::is_auto_merge_head_mismatch(&non_graphql_error));
        assert!(format!("{non_graphql_error:#}").contains("enabling auto-merge"));
    }
}
