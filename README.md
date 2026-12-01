# Kern App

Desktop app (macOS) that treats AI as a team with roles: you describe a feature, Kern takes it
through a workflow you control and ends in verified pull requests.

- **Plan:** [docs/PLAN.md](docs/PLAN.md)
- **Rules for agents and contributors:** [AGENTS.md](AGENTS.md)

## Requirements

- Node 24 and pnpm 10
- Rust (version pinned in `rust-toolchain.toml`)

## Checks

Install dependencies once (`pnpm install`), then run the full monorepo check:

```bash
scripts/check.sh
```

That script runs Rust format/clippy/tests and the pnpm lint/typecheck/test/build scripts in order.
