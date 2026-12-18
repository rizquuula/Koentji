# AGENTS.md — Koentji

## What this is

Rust web service (Leptos SSR + actix-web) — the koentji API-key management service.
The workspace crate is `koentji`.
It runs on the RKE2 cluster in namespace `koentji` with 3 replicas, one pod per node.
PostgreSQL runs on CloudNativePG in the `database` namespace (`main` cluster, service `main-rw`).

The main Deployment runs `v0.8.0` at source `7b16b7239419` for v1/v2 and the redesigned UI.
Keep its `AUTH_V3_PROVIDER=disabled` and `AUTH_V3_ISSUANCE_ENABLED=false`.
Since 14 December 2026 only the separate `koentji-v3` Deployment issues v3.
Build that binary from a clean source tree with `Dockerfile.v3` for Linux amd64.
Use the existing private package with an immutable child digest and a separate
`auth-v3-<source>` tag. Its manifests are under `manifests/koentji/v3/` in AMM.
Do not deploy the legacy app to change v3. See `docs/auth-v3-validation.md`.

## Release pipeline (GHCR)

- Release and deployment image: `ghcr.io/rizquuula/infra-ghcr-io-rizquuula-koentji`
  (the existing private package). The historical `ghcr.io/rizquuula/koentji`
  package is publicly pullable and unused by the deployed release; new releases
  publish only to the private package.
- Pushes do not trigger workflows. Test and Lint run when a pull request
  targeting main opens or reopens. Use manual runs for later revisions.
- For an approved release, push a version tag (`v*.*.*` style), then
  manually run `gh workflow run release.yml --ref "$TAG"` for that tag.
  GitHub Actions builds for `linux/amd64`, pushes `latest` plus the tag to the
  private package, and opens a GitHub Release.
- Registry login uses the repo secret `CR_PAT`.
- The host has no cargo toolchain; build inside `rust:1.91-bookworm` (same image as the Dockerfile builder):
  `docker run --rm -v "$PWD":/app -w /app rust:1.91-bookworm cargo <command>`.

## Lint / audit

- `.github/workflows/lint.yml` runs `cargo audit` plus a docker build gate.
- The audit scans the complete lockfile without advisory ignores. The obsolete
  rsa and h2 exceptions were removed with those dependency paths.
- The stable Leptos 0.8 integration still retains `actix-files` 0.6.10 and
  [RUSTSEC-2026-0443](https://rustsec.org/advisories/RUSTSEC-2026-0443.html).
  Its affected-OS metadata lists Windows; the Linux deployment is outside that
  advisory's affected OS, but the full unfiltered audit remains failing and
  visible. Retaining this dependency is an explicit stability choice, not a
  zero-finding audit result. See `docs/auth-v3-validation.md` for current evidence.

## Deployment (kube / docker)

- kube: manifests live in the `infra-control-panel` repo at `manifests/koentji/`.
  To deploy a new release, pin the private package's verified immutable digest
  in the deployment manifest and apply the reviewed files. The deployed target
  uses the private package directly on all nodes; kube-b's legacy canonical-name
  rewrite remains compatible with historical references.
  Namespace pull Secret `ghcr-regcred` is required by both the app Deployment
  and backup CronJob; preserve their `imagePullSecrets` references. Node registry
  configuration alone did not establish private-pull access on every node.
  The deployed `v0.8.0` Linux/amd64 child is
  `sha256:4a2531d01f6f596e2a5df131eb483292007b95abc05ea5f44c331d074a1bcdf7`.
  The separate `auth-v3-ed8a154f32f5` child is
  `sha256:14cab0aeffc9491e6e28d3df0f356dc94a599e402dc27c036841249c6367c4d7`.
  The tested `v0.7.0` UI and v1/v2 rollback child is
  `sha256:706dbc8f9fbfefd22bb8cfd33ddc4ff0dcad720ab0f3f097327afca921a0ff46`.
  The prior `auth-v3-2823f2dba898` child is
  `sha256:0e48cec60dcc46bc07890e934395e989d2520ab9e1b2ca3f5a8e08c0817dc193`.
  Apply migration 014 before switching web traffic to v0.8.0. The v0.7.0
  web image ignores the preferences table and still records API versions.
  The current issuer requires migration 013. Its prior image still charges
  quota and leaves recorded API versions unchanged. Preserve both migrations
  and the current signed manifest during rollback.
- docker: the image runs anywhere with Docker.
  Run `docker login ghcr.io` (account `rizquuula`), then
  `docker pull ghcr.io/rizquuula/infra-ghcr-io-rizquuula-koentji:<tag>`.
