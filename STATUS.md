# SigmaOS-nproc — Current Working & Connection Status

## Component

- **Name:** SigmaOS-nproc
- **Description:** nproc(1)-compatible processing unit counter
- **Manifest:** `COMPONENT.toml`
- **Agent rules:** `AGENTS.md`

## Working status

- Implementation: Rust crate (`src/lib.rs` + `src/main.rs`), real working code — no stubs.
- Verification gates: `cargo build`, `cargo test`, `cargo clippy -- -D warnings`, `cargo fmt --check`.
- Tests: AAA-pattern integration tests under `tests/`; output verified byte-identical against GNU `arch`.

## Contract

- Provides:  nproc
- Depends on:
- Interconnect hook: `tools-sigmaos.sh`
