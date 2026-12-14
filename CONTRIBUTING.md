# Contributing

Thanks for helping! Issues and pull requests are welcome.

## Development

```bash
git clone https://github.com/hpmszk/infra && cd infra
cargo build
cargo test
cargo fmt --all
cargo clippy --all-targets -- -D warnings
```

Run your build with `cargo run -- <command>`, for example `cargo run -- doctor`.

The code map is in [docs/architecture.md](docs/architecture.md#source-layout). Some guidelines:

- **No fake success.** Every command performs the real operation and checks the result. If something
  needs the user (a browser sign-in, a record at an unsupported DNS host), say so plainly.
- **Data is sacred.** Never delete volumes, databases or DNS records without showing them first.
  Destructive actions need a typed confirmation that `--yes` cannot answer.
- **No secrets in files, arguments or output.** Use `platform::secrets`, and pass values on stdin.
- **Reuse existing sign-ins** before asking for a token.
- Keep user-facing text short and concrete: say what is happening and what to do next.

## Tests

Unit tests cover the pure logic: names and domains, DNS change planning, SPF merging, stack
detection and Dockerfile generation, and the Resend record mapping. Anything that talks to a server,
a DNS provider or Resend should keep its decision logic in a pure function that can be tested.

## Commits and releases

- Use [Conventional Commits](https://www.conventionalcommits.org/): `feat:`, `fix:`, `docs:`,
  `refactor:`, `test:`, `ci:`, `chore:`.
- To release: update the version in `Cargo.toml`, move `Unreleased` entries in `CHANGELOG.md` under
  the new version, commit `chore(release): vX.Y.Z`, then tag and push:

  ```bash
  git tag -a vX.Y.Z -m "vX.Y.Z" && git push origin main vX.Y.Z
  ```

  The [release workflow](.github/workflows/release.yml) builds macOS and Linux binaries (x86_64 and
  arm64) and publishes the GitHub release with checksums. If a build job fails for reasons outside the code
  (for example no macOS runner was available), publish the same tag again from *Actions → Release →
  Run workflow*, or `gh workflow run release.yml -f tag=vX.Y.Z`.
