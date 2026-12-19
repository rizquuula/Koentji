# Contributing to Koentji

Bug reports, documentation fixes and code changes are welcome. For a bug
report, include the Koentji version, your environment, what you expected,
what happened and steps someone can repeat with sample data. For a feature
request, describe what you are trying to accomplish. File public reports on
[GitHub Issues](https://github.com/rizquuula/Koentji/issues).

For potential vulnerabilities, follow the [security policy](SECURITY.md).

## Run it locally

- For a dashboard preview with fictional keys and traffic, run `make mock`
  from the repository root. The first build needs Docker, Node.js, npm and
  internet access. Open the [sample dashboard](http://127.0.0.1:17431/dashboard).
  See the [preview commands](README.md#try-the-ui-with-sample-data) for
  rebuilding and reusing the bundle.
- API, persistence and live dashboard work need the web app and PostgreSQL.
  Host development uses Rust 1.91, `wasm32-unknown-unknown`, `cargo-leptos`,
  Node.js, npm and the OpenSSL development libraries. Use local credentials
  and keep them out of commits. See the [local quick start](README.md#quick-start).

Find the relevant domain, use case and adapter with the
[code map](ARCHITECTURE.md#bounded-contexts-and-code-boundaries). If a
dashboard change affects its data or actions, update the live implementation
and the [mock services](src/mock/).

### Export the browser demo

Run `make mock-build` followed by `node mock/export.mjs`. The
[export script](mock/export.mjs) prints the path to a fresh directory
under `tmp/`. Serve just that directory at the root of a dedicated static
site with directory indexes enabled and `.wasm` served as `application/wasm`.
Check that `/keys?status=expiring` retains its filter after a reload and
that **Mock · Reset** restores the sample data.

## Verify your changes

- Run `make check` for formatting, Clippy and serial Rust tests. Install
  rustfmt and Clippy for Rust 1.91. Point `KOENTJI_TEST_MAINTENANCE_URL` at
  disposable PostgreSQL. The harness creates `koentji_rs_test` and resets
  shared tables. The [isolated Rust test setup](docs/auth-v3-validation.md#reproduction)
  shows how to run the suite with Docker.
- For dashboard or HTTP changes, use the [Playwright setup](end2end/README.md)
  and run `make test-e2e` against disposable PostgreSQL and ClickHouse.
  Check dashboard hydration against the server.
- Run the dependency audit separately on the complete lockfile without ignores.
  See the audit details and regression test coverage in the
  [verification guide](ARCHITECTURE.md#verification-guide).

## Open a pull request

Target `main`, keep the change focused and use conventional commit prefixes
such as `fix:`, `feat:` or `docs:`. Explain what changed and why, link any
related issue and list the checks you ran and any you could not run. For
visible UI changes, include a screenshot with sample data when it helps
reviewers see the difference.

GitHub Actions runs Test and Lint when a pull request to `main` opens or
reopens. Later revisions need manual runs. The E2E workflow is also manual.
