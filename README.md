# Kern App

Desktop app (macOS) that treats AI as a team with roles: you describe a feature, Kern takes it
through a workflow you control and ends in verified pull requests.

- **Plan:** [docs/PLAN.md](docs/PLAN.md)
- **Rules for agents and contributors:** [AGENTS.md](AGENTS.md)

## Requirements

- Node 24 and pnpm 10
- Rust (version pinned in `rust-toolchain.toml`)

## Checks

```bash
pnpm install
pnpm lint && pnpm typecheck && pnpm test && pnpm build
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
