//! Code outside this crate cannot commit without an `Access`. The compiler is the proof.
#[test]
fn only_identity_builds_a_commit() {
    let cases = trybuild::TestCases::new();
    // The same calls with an `Access`, so the failures below have no other cause.
    cases.pass("tests/ui/with_access.rs");
    cases.compile_fail("tests/ui/build_sealed.rs");
    cases.compile_fail("tests/ui/fill_sealed.rs");
    cases.compile_fail("tests/ui/commit_plan.rs");
    cases.compile_fail("tests/ui/build_access.rs");
    cases.compile_fail("tests/ui/commit_step.rs");
}
