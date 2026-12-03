# Game Launcher

A lightweight Windows launcher for Steam, Epic, and manually added games. Your game library and settings stay on your PC.

## Install

Download the latest `Game Launcher_*_x64-setup.exe` from the repository's **Releases** page and run it. Windows may show a SmartScreen notice because the installer is not signed with a commercial code-signing certificate.

## Update

The app checks for updates when it starts. You can also open **Settings → App updates → Check for updates**. Available updates are signed and installed from the app.

## Development

- Install Node.js and Rust.
- Run `npm ci`.
- Run `npm run tauri dev` to start the desktop app.
- Run `npm run build` to build the frontend.

See [RELEASING.md](RELEASING.md) for release setup and publishing instructions.
