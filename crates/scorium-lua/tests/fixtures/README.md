# Scorium conformance fixtures

`conformance/v0.2.1/` is an exact vendored copy of the stable Scorium `0.2.1`
conformance corpus. It contains 56 fixtures and is vendored from the matching
`scorium-spec/conformance/v0.2.1` directory.

`cargo test --locked --workspace --all-features` runs the corpus through
the Rust parser, evaluator, and formatter. To test a different checkout of
the same fixture schema without replacing the vendored copy, set
`SCORIUM_SPEC_FIXTURES` to its `conformance/v0.2.1` directory.
