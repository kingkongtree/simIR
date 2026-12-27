# Contributing to simIR

simIR is licensed under the [Apache License 2.0](LICENSE). By contributing you agree that
your contributions are licensed under those terms and that you have the right to submit them.
See [TRADEMARK.md](TRADEMARK.md) for name and logo usage.

## Developer Certificate of Origin

Every commit in a pull request must carry a sign-off line certifying the
[Developer Certificate of Origin](https://developercertificate.org/):

```text
Signed-off-by: Your Name <you@example.com>
```

Use `git commit -s` to add it; the sign-off identity must match the commit author. Run
`scripts/check-dco.sh <base> <head>` locally before opening a pull request.

## Workflow

1. Branch from `main` and keep each pull request focused on one change.
2. Run the repository gate before opening the pull request:

   ```text
   scripts/check.sh
   ```

   The gate covers formatting, clippy, the documentation gate, unit and integration tests,
   and knowledge-base ingest and evaluation. For dependency changes also run the cargo-deny
   license and supply-chain check against `deny.toml` and the `scripts/gen-sbom.py` self-check.
3. Open the pull request against `main` and state the contract change and the evidence
   (test, gate, or trace) that supports it.

## Change rules

- Documentation follows [docs/DOCS.md](docs/DOCS.md); decisions follow
  [docs/adr/README.md](docs/adr/README.md).
- Dependency policy follows [deny.toml](deny.toml): permissive licenses only, crates.io only.
  Adding a third-party crate requires an ADR first.
- Report security problems privately to the maintainers instead of opening a public issue.
