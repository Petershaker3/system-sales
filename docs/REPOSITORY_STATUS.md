# Repository status and branch roles

Updated on 2026-12-07 after consolidating **Mobile Shop System v1.1.4** onto `main`.

## Authoritative Branches

| Role | Branch | Notes |
| --- | --- | --- |
| Official default branch | `main` | Consolidated production source for Mobile Shop System v1.1.4 (migrations `0001`–`0058`). |
| Archived pre-consolidation `main` | `archive/legacy-main-2026-12-07` | Preserves original `main` commit `32f5c33df0732d4910ef0c11ae927c413b6cd3cc` prior to fast-forward promotion. |
| Archived divergent `cb36c89e` | `archive/cb36c89e-divergent-2026-10-21` | Preserves `3615091315aa7ca601ae8f0d78703e29b6410409` (reconciled in [`2026-11-24-feature-reconciliation.md`](audits/2026-11-24-feature-reconciliation.md)). |

## Consolidation Summary

- **Baseline promoted:** `arena/a4478358-system-sales` (`6595b33a3e092d74982c305707a7a8ed099ae44f`) is a strict descendant of the previous `main` (`32f5c33`), `review/r1-bundle` (`021f8d4`), `arena/332710ba-system-sales` (`71611b0`), `arena/0c9b90ed-system-sales` (`74ef183`), `arena/674ddf06-system-sales` (`a6d1580`), `arena/d6e5ae21-system-sales` (`1956702`), and `arena/03ca3ea8-system-sales` (`8946909`).
- **PR #1 & PR #2:** PR #2 merged `arena/a4478358-system-sales` into `arena/03ca3ea8-system-sales` (`682d92d`, identical tree to `6595b33`). Both PR #1's base (`74ef183`) and head (`a6d1580`) are ancestors of `main`.
- **v1.1.4 Phase C/D & `verify-0058` integration:** All 61 Phase C/D changes (migration `0058`, repair attestation, daily event breakdown, unit editing, UI/RTL updates, and version `1.1.4` metadata) plus the isolated `repairs.rs` attestation integration test from `arena/verify-0058` (`b3fb334`) are consolidated on `main`.
- **Release package correlation (`Mobile Shop System v1.1.4`):**
  - `Cargo.toml`, `package.json`, `package-lock.json`, `Cargo.lock`, and `src-tauri/tauri.conf.json` all record version `1.1.4`.
  - **CI vs local build flags:** `src-tauri/Cargo.toml` keeps `[profile.release]` (`lto = true`, `codegen-units = 1`, `opt-level = 3`, `panic = "abort"`, `strip = true`) for CI and high-memory hosts. Local low-memory Windows release builds (e.g., ~6.9 GB RAM) use `--config` overrides (`lto = false`, `codegen-units = 16`, `package.mobile-shop-system.opt-level = 1`) without editing `Cargo.toml`, producing a slightly larger standalone executable (~15.08 MB vs ~13.08 MB LTO CI build).
  - Release binaries, installers, and shop databases are **never committed** as source code; SHA-256 manifests (`SHA256SUMS.txt`) and `BUILD-INFO.txt` accompany release packages externally.

## Verification & Operational Boundary

- Automated frontend, SQLite reconciliation, migration (`0001`–`0058`), and Rust workspace test suites verify synthetic and isolated database behavior.
- Production deployment remains separate from repository maintenance: live acceptance still requires a parallel working day in the shop with cash drawer and physical stock reconciliation. See [the recovery preparation audit](audits/2026-11-24-recovery-preparation.md) for historical branch reconciliation notes.
