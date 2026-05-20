# Repository Guidelines

## Project Structure & Module Organization

Sangam is a Rust workspace with a Tauri desktop app. Core runtime code lives in `crates/core/src`, organized by domain: `discovery`, `networking`, `peers`, `tasks`, `metrics`, `logging`, `models`, and `utils`. Core integration tests are in `crates/core/tests`. The desktop app is in `apps/desktop`: React/TypeScript source lives in `apps/desktop/src`, shared UI components in `src/components`, pages in `src/pages`, hooks in `src/hooks`, and Tauri Rust glue in `apps/desktop/src-tauri`.

## Build, Test, and Development Commands

Run commands from the repository root unless noted.

- `cargo run -p sangam-core`: run the core runtime.
- `cargo build`: build the default workspace member, `crates/core`.
- `cargo build --workspace`: build core plus the Tauri crate; requires platform Tauri dependencies.
- `cargo fmt --all --check`: verify Rust formatting.
- `cargo clippy -p sangam-core --all-targets -- -D warnings`: lint core code.
- `cargo test -p sangam-core`: run core tests.
- `npm run desktop:dev`: start the Vite desktop frontend.
- `npm run desktop:build`: type-check and build the desktop frontend.
- `npm run desktop:tauri -- dev`: run the full Tauri desktop app.

Install desktop dependencies with `npm install` in `apps/desktop` before running desktop commands.

## Coding Style & Naming Conventions

Rust uses edition 2024 and standard `rustfmt` formatting. Keep shared runtime behavior in `sangam-core`; keep Tauri command code thin. Prefer typed structures and explicit error handling over ad hoc strings. TypeScript uses React components with PascalCase filenames for components and pages, kebab-case hook files such as `use-runtime-data.ts`, and small utilities in `src/lib`.

## Testing Guidelines

Add Rust tests for changes to discovery, networking, task lifecycle, peer registry, metrics, or logging behavior. Place integration tests in `crates/core/tests` and name files after the behavior under test, for example `networking.rs` or `discovery.rs`. Run `cargo test -p sangam-core` before opening a pull request; run workspace tests when touching Tauri integration.

## Commit & Pull Request Guidelines

Recent commits use short imperative or Conventional Commit-style messages, such as `fix(ci): ...` and `docs: ...`. Keep commits focused. Pull requests should explain what changed, why it changed, and how it was verified. Link related issues, note skipped checks, and include screenshots or recordings for visible desktop UI changes.

## Security & Configuration Tips

Do not report vulnerabilities in public issues; follow `SECURITY.md`. Treat the runtime as a prototype for trusted machines and networks only. Keep dependency and lockfile changes intentional, especially the patched GTK/glib crates in the workspace `Cargo.toml`.
