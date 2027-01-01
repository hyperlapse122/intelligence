# Deployment assets

- [Orbit installer and systemd timer](sources/installation.md)
- [Native service images and cluster manifests](native/README.md)
- [Worker release instructions](../apps/cloud/README.md)

The installer reads the repository's application sources and builds the Rust host. Keep the installed path under the selected prefix stable for existing service units. Application code, tests and SDK integrations belong in the [monorepo projects](../docs/orbit-architecture.md).
