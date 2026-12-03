# Kern App

Desktop app (macOS) that treats AI as a team with roles: you describe a feature, Kern takes it
through a workflow you control and ends in verified pull requests.

- **Plan:** [docs/PLAN.md](docs/PLAN.md)
- **Design system:** [docs/design.md](docs/design.md)
- **Rules for agents and contributors:** [AGENTS.md](AGENTS.md)
- **macOS release (DMG):** [docs/release.md](docs/release.md)

## Requirements

- Node 24 and pnpm 10
- Rust (version pinned in `rust-toolchain.toml`)

## Development

Compile `kernd` and open the desktop shell (Electron):

```bash
pnpm dev
```

The header shows connection status to `kernd` and the daemon version when connected.

### Web-only renderer (`dev:web`)

Run `kernd` manually in another terminal, read the `ready` line for the port, then point the web dev server at it (token only in the dev server env, never in the production build):

```bash
KERND_TOKEN="$(openssl rand -base64 32 | tr '+/' '-_' | tr -d '=')" cargo run -p kernd
# use the port from the ready line, for example:
KERND_URL=ws://127.0.0.1:54321/ws KERND_TOKEN="$KERND_TOKEN" pnpm dev:web
```

## Checks

Install dependencies once (`pnpm install`), then run the full monorepo check:

```bash
scripts/check.sh
```

That script runs Rust format/clippy/tests, the pnpm lint/typecheck/test/build scripts, and the Vitest acceptance suite in `tests/` (including F-06 DMG checks on macOS).
