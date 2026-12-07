# AGENTS.md — Koentji

## What this is

Rust web service (Leptos SSR + actix-web) — the koentji API-key management service.
The workspace crate is `koentji`.
It runs on the RKE2 cluster in namespace `koentji` with 3 replicas, one pod per node.
PostgreSQL runs on CloudNativePG in the `database` namespace (`main` cluster, service `main-rw`).

## Release pipeline (GHCR)

- Release and deployment image: `ghcr.io/rizquuula/infra-ghcr-io-rizquuula-koentji`
  (the existing private package). The historical `ghcr.io/rizquuula/koentji`
  package is publicly pullable; new releases publish only to the private package.
- CI/CD: `.github/workflows/release.yml`. Push a git tag (`v*.*.*` style).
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
  in the deployment manifest and apply the reviewed files. The prepared target
  uses the private package directly on all nodes; kube-b's legacy canonical-name
  rewrite remains compatible with historical references.
  The cluster pulls this image without an imagePullSecret.
- docker: the image runs anywhere with Docker.
  Run `docker login ghcr.io` (account `rizquuula`), then
  `docker pull ghcr.io/rizquuula/infra-ghcr-io-rizquuula-koentji:<tag>`.
