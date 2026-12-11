// required to satisfy GraphQL interfaces for the `PullRequest` type
type GitObjectID = String;
#[expect(clippy::upper_case_acronyms)]
type URI = String;

#[derive(graphql_client::GraphQLQuery)]
#[graphql(
    schema_path = "src/gh/github.graphql",
    query_path = "src/gh/queries/create_pr.gql"
)]
pub struct CreatePrInternal;

pub use create_pr_internal::{
    ResponseData as CreatePrResponseData, Variables as CreatePrVariables,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_head_ref_oid_from_created_pull_request() {
        let response = serde_json::from_value::<CreatePrResponseData>(serde_json::json!({
            "createPullRequest": {
                "pullRequest": {
                    "id": "PR_1",
                    "number": 1,
                    "url": "https://github.com/o/r/pull/1",
                    "headRefOid": "0123456789abcdef0123456789abcdef01234567",
                    "mergeQueue": null
                }
            }
        }))
        .expect("valid GraphQL response");

        let pr = response
            .create_pull_request
            .expect("createPullRequest payload")
            .pull_request
            .expect("pullRequest");
        assert_eq!(pr.head_ref_oid, "0123456789abcdef0123456789abcdef01234567");
    }
}
