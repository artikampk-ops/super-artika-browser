# Super ARTIKA Browser

Rust + Tauri 2 rebuild of ARTIKA Browser (from `artikampk-ops/artika-control-plane`). It is a restricted, multi-profile workspace browser for X and Discord, built for old PCs (4 GB RAM, Zorin OS and Windows 10). It talks to the existing ARTIKA server on Render, with no server changes.

- **Plan:** [docs/PLAN.md](docs/PLAN.md) (architecture, milestones, testing, releases, and a feature inventory of 1.3.14)
- **Current milestone:** M0 feasibility gate. See [docs/M0-CHECKLIST.md](docs/M0-CHECKLIST.md).

## Layout
- `spike/m0/`: M0 test app (throwaway). Rust in `src-tauri/`, plain HTML shell in `ui/`.
- `scripts/measure-tree.ps1`, `scripts/measure-tree.sh`: memory of an app's whole process tree, used to compare with 1.3.14.
- `.github/workflows/m0-build.yml`: tests and builds M0 for Windows (NSIS) and Linux (AppImage, deb).

## Building M0 locally
You need Rust (rustup), Node 20+ and, on Linux, `libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libayatana-appindicator3-dev`.
```bash
cd spike/m0
npm install
npm run icons
npm run build
```
Run the policy tests with `cargo test --manifest-path spike/m0/src-tauri/Cargo.toml`.
