// required to satisfy GraphQL scalar for `PullRequest.headRefOid`
type GitObjectID = String;

#[derive(graphql_client::GraphQLQuery)]
#[graphql(
    schema_path = "src/gh/github.graphql",
    query_path = "src/gh/queries/get_pr_head_oid.gql"
)]
pub struct GetPrHeadOidInternal;

pub use get_pr_head_oid_internal::{
    ResponseData as GetPrHeadOidResponseData, Variables as GetPrHeadOidVariables,
};

/// Minimal live state of a PR fetched after an `enablePullRequestAutoMerge`
/// GraphQL failure to determine whether the head commit moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrHeadState {
    pub head_oid: String,
    pub is_open: bool,
}

impl From<GetPrHeadOidResponseData> for Option<PrHeadState> {
    fn from(value: GetPrHeadOidResponseData) -> Self {
        let Some(get_pr_head_oid_internal::GetPrHeadOidInternalNode::PullRequest(pr)) = value.node
        else {
            return None;
        };
        Some(PrHeadState {
            head_oid: pr.head_ref_oid,
            is_open: matches!(pr.state, get_pr_head_oid_internal::PullRequestState::OPEN),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_open_and_closed_pull_request_head_state() {
        let open = serde_json::from_value::<GetPrHeadOidResponseData>(serde_json::json!({
            "node": {
                "__typename": "PullRequest",
                "headRefOid": "cafebabe",
                "state": "OPEN"
            }
        }))
        .expect("valid GraphQL response");
        assert_eq!(
            Option::<PrHeadState>::from(open),
            Some(PrHeadState {
                head_oid: "cafebabe".into(),
                is_open: true,
            })
        );

        let merged = serde_json::from_value::<GetPrHeadOidResponseData>(serde_json::json!({
            "node": {
                "__typename": "PullRequest",
                "headRefOid": "cafebabe",
                "state": "MERGED"
            }
        }))
        .expect("valid GraphQL response");
        assert_eq!(
            Option::<PrHeadState>::from(merged),
            Some(PrHeadState {
                head_oid: "cafebabe".into(),
                is_open: false,
            })
        );
    }

    #[test]
    fn ignores_missing_or_non_pull_request_nodes() {
        let missing = serde_json::from_value::<GetPrHeadOidResponseData>(serde_json::json!({
            "node": null
        }))
        .expect("valid GraphQL response");
        assert_eq!(Option::<PrHeadState>::from(missing), None);

        let issue = serde_json::from_value::<GetPrHeadOidResponseData>(serde_json::json!({
            "node": {
                "__typename": "Issue"
            }
        }))
        .expect("valid GraphQL response");
        assert_eq!(Option::<PrHeadState>::from(issue), None);
    }
}
