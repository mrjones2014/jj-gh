// required to satisfy GraphQL scalar for `EnablePullRequestAutoMergeInput`
type GitObjectID = String;

#[derive(graphql_client::GraphQLQuery)]
#[graphql(
    schema_path = "src/gh/github.graphql",
    query_path = "src/gh/queries/enable_auto_merge.gql"
)]
pub struct EnableAutoMergeInternal;

pub use enable_auto_merge_internal::{
    PullRequestMergeMethod, ResponseData as EnableAutoMergeResponseData,
    Variables as EnableAutoMergeVariables,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn include_stack_is_sent_as_a_graphql_variable() {
        for include_stack in [false, true] {
            let variables = EnableAutoMergeVariables {
                pr_id: "PR_node".into(),
                method: PullRequestMergeMethod::MERGE,
                include_stack,
                expected_head_oid: None,
            };
            let json = serde_json::to_value(variables).unwrap();
            assert_eq!(json["includeStack"], include_stack);
        }
    }

    #[test]
    fn expected_head_oid_is_sent_when_provided_and_null_when_omitted() {
        let with_oid = EnableAutoMergeVariables {
            pr_id: "PR_node".into(),
            method: PullRequestMergeMethod::SQUASH,
            include_stack: false,
            expected_head_oid: Some("0123456789abcdef0123456789abcdef01234567".into()),
        };
        let with_oid_json = serde_json::to_value(with_oid).unwrap();
        assert_eq!(
            with_oid_json["expectedHeadOid"],
            "0123456789abcdef0123456789abcdef01234567"
        );

        let without_oid = EnableAutoMergeVariables {
            pr_id: "PR_node".into(),
            method: PullRequestMergeMethod::SQUASH,
            include_stack: true,
            expected_head_oid: None,
        };
        let without_oid_json = serde_json::to_value(without_oid).unwrap();
        assert!(without_oid_json["expectedHeadOid"].is_null());
    }
}
