# Scorium conformance fixtures

`conformance/v0.2.0/` is an exact vendored copy of the stable Scorium `0.2.0`
conformance corpus. It contains 34 fixtures and is sourced from
`scorium-spec` commit `4605e075d4c5cfd2ebfe5577004428467ad6a37f`.

`cargo test --locked --workspace --all-features` runs the corpus through
the Rust parser, evaluator, and formatter. To test a different checkout of
the same fixture schema without replacing the vendored copy, set
`SCORIUM_SPEC_FIXTURES` to its `conformance/v0.2.0` directory.
