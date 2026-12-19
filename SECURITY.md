# Security policy

## Report a vulnerability privately

Use [GitHub private vulnerability reporting](https://github.com/rizquuula/Koentji/security/advisories/new)
to contact the maintainer. Keep vulnerability details out of public issues,
pull requests and discussions while the report is under review.

Include what you can reproduce with fictional data on a local instance.

- Identify the release tag or commit, the affected component and the API
  version if relevant. The web app and v3 issuer can run different revisions.
- Describe the setup, the permissions required, the steps you took and the
  expected and observed results.
- Explain the impact. For example, could one administrator see another's
  data, or could a revoked key still authorize a request?

Remove API keys, device identifiers, session cookies, authorization headers,
private keys and personal information from logs and screenshots. Use a
disposable database and systems you have permission to test.

## Reproduce a report

The [local setup](README.md#quick-start) runs the web app and PostgreSQL.
The [browser preview](README.md#try-the-ui-with-sample-data) simulates
authentication and stores fictional data in the current tab. Use the real
server to verify access control, quota or session behavior. The default
web setup leaves v3 issuance disabled. See the [v3 server guide](docs/auth-v3-server.md)
for the separate issuer.

For ordinary bugs or documentation fixes, see [Contributing](CONTRIBUTING.md).
