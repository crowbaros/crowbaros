// SPDX-License-Identifier: MIT
//! Integration check verifying CrowbarOS workspace layering and hygiene rules.

#[test]
fn workspace_layering_and_hygiene_hold() {
    let Some(root) = xtask::repo_root() else {
        panic!("failed to resolve repository root");
    };
    if let Err(errors) = xtask::check_repo(&root) {
        panic!("workspace guardrail violations:\n{}", errors.join("\n"));
    }
}
