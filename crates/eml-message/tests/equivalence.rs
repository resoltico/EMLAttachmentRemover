//! WP1 refactor guard. Remove this target once recursive policy is the sole policy.
mod corpus;

#[test]
fn top_level_policy_matches_the_baseline_corpus() {
    corpus::verify(eml_message::prepare_message);
}
