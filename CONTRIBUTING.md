# Contributing

Sykli is small on purpose. Before proposing a change, read the product
boundaries in [`AGENTS.md`](AGENTS.md): they are the normative list of what
sykli is not. A feature that makes sykli a server, a scheduler, a datastore, or
an interpreter of what results mean belongs in another tool.

## The gate

Every change is evaluated by sykli's own declared graph. Run it before
opening a pull request:

```bash
cargo run --quiet --locked -- run sykli.json --json
```

That is what CI runs.

A behaviour change comes with a test that fails before the change and passes
after: an integration test in `tests/` or a unit test beside the code. A new
test file goes into the `inputs` of the `fmt`, `clippy` and `test` tasks in
`sykli.json`, followed by `cargo run --quiet -- lock sykli.json`.

The Unix test suite needs one host tool beyond cargo and the standard
utilities: `jq`. `tests/ci_review_pr.rs` executes the CI workflow's run
scripts hermetically and symlinks the real `jq` into its stubbed `PATH` for
the review job's auth check, so `jq` must be installed on the host running
the tests (Apple-bundled `/usr/bin/jq` on macOS, preinstalled on the GitHub
hosted runner images); the test fails loudly, naming the missing tool, when
it is absent.

## Pull requests

- Branch from `main`, one concern per pull request, targeting `main`.
- `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`,
  and `cargo test --workspace --locked` are part of the gate; a red gate does
  not merge.
- A contract or receipt schema change needs a new schema version; existing
  identities never change meaning.
- Commit messages: conventional prefixes (`feat:`, `fix:`, `docs:`, `ci:`),
  the body says why.

## Releases

Bump `version` in `Cargo.toml`, add the section to `CHANGELOG.md`, and push a
tag `vX.Y.Z` that matches the crate version; the release workflow refuses a
mismatch. It builds the tarballs and the Homebrew formula.
