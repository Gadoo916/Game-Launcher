# Windows releases and updates

## One-time GitHub setup

1. Add the private signing key from `.tauri/launcher.key` as the repository Actions secret `TAURI_SIGNING_PRIVATE_KEY`.
2. The key was generated without a password, so `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` can stay unset.
3. Never commit or share `.tauri/launcher.key`. The public key is embedded in `src-tauri/tauri.conf.json` and is safe to publish.

## Publish a version

Keep the versions in `package.json`, `src-tauri/tauri.conf.json`, and `src-tauri/Cargo.toml` identical. Push the changes and create a matching version tag, for example `v0.1.0`. The release workflow builds a signed Windows NSIS installer, publishes it to GitHub Releases, and uploads `latest.json` for the in-app updater.

Users can install the first version from the release installer. Later releases can be checked and installed from Settings in the app.
