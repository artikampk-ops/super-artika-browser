# Super ARTIKA Browser

Rust + Tauri 2 rebuild of ARTIKA Browser (from `artikampk-ops/artika-control-plane`). It is a restricted, multi-profile workspace browser for X and Discord, built for old PCs (4 GB RAM, Zorin OS and Windows 10). It talks to the existing ARTIKA server on Render, with no server changes.

- **Plan:** [docs/PLAN.md](docs/PLAN.md) (architecture, milestones, testing, releases, and a feature inventory of 1.3.14)
- **Current milestone:** M0 feasibility gate. See [docs/M0-CHECKLIST.md](docs/M0-CHECKLIST.md).

## Layout
- `crates/policy`: which X/Discord pages and requests a restricted user may not use (port of 1.3.14 `account-policy.js`, same test cases).
- `crates/api`: typed client for the existing ARTIKA server: register, sign-in, workspace, logout, session key, session bundle.
- `crates/transfer`: session-transfer envelopes (RSA-OAEP-SHA256 + AES-256-GCM), checked in both directions against 1.3.14's own code.
- `tests/server/artika_admin.py`: pinned copy of the server (artika-control-plane `server/artika_admin.py` at 53531c9), used only by the contract test. Refresh it when the server changes.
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

## Testing the crates
`cargo test --workspace` from the repo root. The contract test starts the real server with Python 3 (set `ARTIKA_PYTHON` if it isn't `python3`/`python`), and the transfer test runs 1.3.14's decrypt code with Node. Without them those tests are skipped locally; CI sets `ARTIKA_CONTRACT_REQUIRED=1` so they always run there.
