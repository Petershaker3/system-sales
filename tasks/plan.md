# Risk Closure Plan: Repair Parts and Cancellation Reporting

## Objective

Reduce the reviewed repair, inventory, cancellation-date, and report risks in the existing isolated worktree. Preserve the owner's policy: never infer a part's fate, cancellation date, wallet source, or financial cost. A saleable return restores one unit at its recorded issue cost; damaged stock is separately recorded with one loss; consumed parts remain costed to the repair. Any unresolved disposition keeps the financial settlement incomplete.

This work can produce a synthetically verified candidate. It cannot establish production readiness: repository policy requires a real working-day acceptance with drawer and stock reconciled, and this task is restricted to synthetic databases and the isolated worktree.

## Baseline and Boundaries

- Worktree: `E:/audit-system-sales-a89-20261127`.
- Observed HEAD: `1d34c2c9422d9a8ba743b6c007b037e99943088d` (detached).
- Existing local changes cover repair, inventory, report, test, demo and CSS files. Preserve all unrelated modifications and the untracked favicon.
- No commit, push, merge, deployment, installed-app access, shop database access, or real-backup use.
- All database tests use in-memory or temporary synthetic SQLite databases. UI tests use demo fixtures only.
- Do not change existing migration files; any schema change requires a new migration and a focused compatibility test.

## Open-source patterns reviewed

1. Odoo's scrap workflow creates a traceable stock operation, retains a source document/reason, and routes unusable items to a virtual loss location. Its documentation describes recording the loss in inventory valuation when configured. This supports preserving a link from repair issue to return/loss, while this project keeps its own valuation policy.
   - [Odoo: Scrap inventory](https://www.odoo.com/documentation/19.0/applications/inventory_and_mrp/inventory/warehouses_storage/inventory_management/scrap_inventory.html)
   - [Odoo: scrap valuation](https://www.odoo.com/documentation/19.0/applications/inventory_and_mrp/inventory/inventory_valuation/scrapped_inventory_valuation.html)
   - [Odoo stock move source](https://github.com/odoo/odoo/blob/20.0/addons/stock/models/stock_move.py)
2. ERPNext models material issue as a stock transaction and exposes the resulting stock/account ledger records for traceability. This supports a movement ledger plus a repair/source reference, rather than editing stock totals without an event.
   - [ERPNext: Stock Entry](https://docs.frappe.io/erpnext/stock-entry)
   - [ERPNext: Material Issue purpose](https://docs.frappe.io/erpnext/v13/user/manual/en/stock/articles/stock-entry-purpose)
   - [ERPNext Stock Entry source](https://github.com/frappe/erpnext/blob/develop/erpnext/stock/doctype/stock_entry/stock_entry.py)

These sources are design references, not authority for this application's accounting policy. Do not copy their accounting, warehouse, or valuation rules.

## Work packages

### 1. Inventory and migration invariants

Files: `src-tauri/src/data/migrations/0056_repair_part_dispositions.sql`, `src-tauri/src/data/migrations/mod.rs`, `src-tauri/src/data/repositories/repair.rs`, `src-tauri/src/services/inventory/stock.rs`, `src-tauri/src/services/repair.rs`.

- Verify the SQLx embedded migrator discovers migration 0056 and preserves existing rows, including legacy cancellations with and without an audit date.
- Require an issue movement for every inventory-linked part, link it to its repair and captured cost, and keep issue/disposition/loss records append-only.
- Require every issued unit to have exactly one documented disposition before cancellation cost settlement completes.
- Reject or correctly bind serial-tracked quantity stock. The current stock removal API can return retired unit IDs; the repair path must never leave a registered unit marked sellable after reducing the product quantity.
- Make issue retries safe. Repeating the same request after a lost response must not decrement a second unit; an intentional second issue must remain possible.
- Prevent ambiguous mixed legacy and linked costs from being silently replaced by the linked sum. Keep the repair pending until each included cost has an owner-confirmed basis.
- Confirm return movements reverse the original issue at the original cost; damaged items remain outside sellable quantity and create exactly one loss; consumed items remain costed once.
- Keep existing aggregate/free-text historical costs unresolved unless an owner-confirmed rule supports a correction path. Do not fabricate links.

Acceptance: actual SQLx migration succeeds on a fresh synthetic DB and populated prior-version DB; integrity and foreign-key checks are clean; retry/duplicate requests cannot duplicate stock or loss events; unconfirmed dispositions remain unsettled.

### 2. Evidence and authorization boundary

Files: `src-tauri/src/services/repair.rs`, `src-tauri/src/commands/repair.rs`, `src/screens/repairs/RepairsScreen.vue`, migration 0056 only if approved.

- Review whether the current required free-text evidence is an acceptable owner attestation or whether proof must include a stored attachment/document reference. The present implementation accepts any nonblank text and the final disposition can automatically complete the settlement.
- Keep owner approval, actor identity, evidence, timestamp, and resulting stock movement in the same transaction.
- Do not introduce an attachment-storage/schema design without an explicit owner decision. If a verifiable artifact is required, stop that slice at the decision gate and leave settlement pending.

Acceptance: no disposition succeeds with blank evidence or without required approval; audit failure rolls back disposition and inventory changes; the evidence policy is explicit and reviewable.

### 3. Cancellation dates and financial report messaging

Files: `src-tauri/src/data/repositories/repair.rs`, `src-tauri/src/services/repair.rs`, `src/screens/repairs/RepairsScreen.vue`, `src/screens/reports/ReportsScreen.vue`, API/DTO files.

- Keep undated cancellations out of period totals and expose them as review items; suggestions remain display-only.
- Record only the selected date, with authorization and an audit record in the same transaction.
- Test local-day boundaries, month boundaries, dates before creation, future dates, concurrent duplicate corrections, and audit-write rollback.
- Reject selected cancellation dates before an already-recorded delivery, unless the owner explicitly defines a different correction policy. Validate the date in the backend as a calendar-day value, not only as an arbitrary millisecond instant from the form.
- Define expected report rows for separate intake, delivery, cancellation, and later parts-settlement periods before changing aggregation. Current aggregation skips the ticket's deposit/delivery contributions whenever its current status is cancelled, so a historical period may be rewritten by a later cancellation.
- Surface unresolved part settlements in the report context when they make repair net or combined net unavailable, with a direct path to the repair review screen.

Acceptance: no date is backfilled from a suggestion; a confirmed manual date enters only its selected local period; unresolved cost is shown as unresolved with a visible reason; clean periods remain calculable.

### 4. Operational visibility and UI quality

Files: `src/screens/repairs/RepairsScreen.vue`, `src/screens/reports/ReportsScreen.vue`, `src/styles/tokens.css`, `src/styles/mobile.css`, demo API/types.

- Make pending part settlements and recorded damaged-stock entries findable to an authorized manager, without counting damaged quantity as sellable inventory. The new damaged/loss tables currently have no production read query; repair-ticket details expose disposition evidence only when the ticket itself is reachable.
- Keep the demo explicitly synthetic; do not present its fixed mock cost or mock stock response as a real accounting test.
- Replace new inline spacing literals with project tokens/classes; preserve the tested mobile navigation breakpoints.
- Check permission states, empty/pending/complete states, keyboard operation, error/retry behavior, and report navigation.

Acceptance: UI communicates unresolved dates and costs accurately, restricted users cannot read/record manager-only part details, and no action changes a financial record without its corresponding backend operation.

### 5. Verification and closeout

- Rust/SQLx: focused repair and migration integration tests, then full `cargo test` in `src-tauri` if toolchain is available.
- Migration fixtures: exercise SQLx upgrade from populated versions 54 and 55 to 56; verify checksums, retained rows, integrity, and foreign keys.
- Add regression cases for a serial-tracked quantity product, mixed old/free-text plus newly linked costs, duplicate/lost-response issue requests, zero-cost parts, and period-split intake/delivery/cancellation/disposition.
- Synthetic SQLite reconciliation tests: fresh upgrade, populated upgrade, preserved totals, integrity and foreign keys.
- Frontend: `npm run typecheck`, `npm run test:unit`, `npm run build`, and `scripts/demo-smoke.mjs` against the local synthetic demo.
- Browser: check 320px navigation and keyboard access; exact and adjacent wrap boundaries; coarse pointer; reports warning navigation; part disposition form. Record browser rounding if exact CSS widths cannot be represented.
- Design-kit gates: first discover whether the listed scripts exist in the repository. If absent, record them as unavailable; do not call a skipped/unavailable gate a pass. Capture and inspect screenshots for the affected UI states.
- Final code review: inspect complete diff, `git diff --check`, and status. Confirm no protected data, commits, or remote changes.

## Risks and gates

| Risk | Severity | Closure |
|---|---|---|
| Free-text evidence may be weaker than the requested proof | High | Owner decision if a verifiable artifact is required; do not invent evidence storage |
| Settlement logic can affect inventory and profit | High | SQLx integration coverage and invariant checks before considering merge |
| Historical parts have no reliable issue link | High | Keep unlinked costs unsettled and explain the operational review path |
| New migration changes startup behavior | High | SQLx fresh/populated upgrade tests; preserve prior migration checksums |
| Demo has simplified inventory behavior | Medium | Treat demo as UI-only; test accounting in real synthetic SQLite/SQLx |
| Production readiness needs an actual working-day reconciliation | High | Remains unverified under current synthetic-only boundary |
| A serial-tracked product may be issued while its registered unit remains in-stock | High | Owner decides eligibility; either implement unit-level issue/return history or explicitly disallow tracked products |
| A repeated issue request after response loss may deduct another unit | High | Add request identity/idempotency and verify intended duplicate semantics |
| A linked issue may replace or hide pre-existing aggregate/free-text cost | High | Keep mixed rows unresolved until the owner-approved correction path is defined |
| Cancellation may rewrite historical repair-period figures | High | Agree an event-period accounting table before changing report aggregation |
| Cancellation date can be submitted as a non-calendar instant or before delivery | High | Server-side day validation and delivered-date boundary tests |
| Damaged stock/loss rows have no app query for cross-ticket inspection | Medium | Add a permissioned read/report path and test that damaged goods never enter sellable stock |

## Independent review update

An independent model reviewed this plan against the worktree and added the gates above. It identified the serial-unit and mixed-cost paths in source code, not in a test run. Verified references include:

- `src-tauri/src/services/inventory/stock.rs`: quantity removal returns registered unit IDs when it consumes registered units.
- `src-tauri/src/services/repair.rs`: repair issue records a quantity movement but does not use those returned IDs; delivery cost uses the linked issue sum if any issue exists.
- `src-tauri/src/data/repositories/repair.rs`: linked-cost aggregation ignores unlinked free-text history.
- `src-tauri/src/data/migrations/0056_repair_part_dispositions.sql`: the historical-data guard applies only when the repair has no linked issues.
- `src-tauri/src/data/repositories/repair.rs`: cancelled tickets return from the financial bucket before their creation/delivery revenue slices are added.
- The current evidence value is nonblank free text; no document or attachment reference is persisted.

## Product-owner decisions required before dependent implementation

The owner approved these policies in the conversation on 2026-11-28:

1. Reject registered serial/IMEI-tracked products as repair parts until issue, return, damage, and consumption can update each unit record consistently.
2. A manager's written description is acceptable evidence. Require nonblank text and retain actor, timestamp, and audit linkage; do not claim an attachment was retained.
3. Preserve intake and delivery in their original event periods. Show cancellation impact in the period of its documented local calendar date. A manually selected cancellation date cannot precede delivery.
4. Keep mixed legacy aggregate/free-text cost unresolved and block silent replacement or settlement until the old value is explicitly reconciled.
5. Add a persistent SQLx idempotency key so retrying the same issue request cannot deduct stock twice; a deliberate additional issue must use a new key.

These decisions close the owner-policy gates. The implementation and tests below remain subject to the synthetic-only and no-commit/no-push boundaries.

## Task list and checkpoints

1. Baseline and independent code review: completed.
2. Obtain owner decisions: completed; policies recorded above.
3. Add synthetic regression tests for approved policies, including migration and cancellation boundaries: implemented; SQLite reconciliation suite passed 28 tests.
4. Data/migration slice: inventory gates, legacy-cost guard, idempotency and rollback: implemented in the isolated worktree; actual Rust/SQLx execution remains blocked because `cl.exe` is unavailable.
5. Cancellation/report slice: event-period semantics, local-date validation, unresolved-cost messaging: implemented and covered by synthetic SQLite/frontend unit tests; production database behavior remains unverified.
6. UI/demo slice: authorization, damaged-stock findability, responsive/keyboard and synthetic behavior: implemented; `npm run typecheck` passed, `npm run test:unit` passed 306 tests, and `npm run build` passed. `scripts/demo-smoke.mjs` did not run because `puppeteer-core` is missing; no visual/browser interaction verification was completed.
7. Full synthetic verification and implementation review: completed after the fixes. Full `cargo test -j 1` passed with the installed MSVC toolchain; `cargo fmt --check` remains non-clean due broad pre-existing formatting differences.
8. Final report with pass/fail/skipped evidence, remaining risks, and readiness status: completed; Rust/SQLx suite passed, with three intentionally ignored Windows Credential Manager tests. Production readiness remains unverified.

### Verification record (2026-11-28)

- `python scripts/sqlite-reconciliation-test.py`: PASS, 28 tests.
- `npm run test:unit`: PASS, 306 tests across 13 suites.
- `npm run typecheck`: PASS.
- `npm run build`: PASS, with existing ineffective dynamic-import and >500 kB chunk warnings.
- `git diff --check`: PASS.
- Initial direct-shell Cargo attempt: BLOCKED before crate compilation because `cl.exe` was not on PATH; Visual Studio Build Tools was later found and loaded explicitly as recorded below.
- `scripts/demo-smoke.mjs`: NOT RUN; Node could not resolve `puppeteer-core` imported by the demo launcher.
- `cargo fmt --check`: FAILS on widespread formatting differences across the existing repository; formatting was not applied to avoid rewriting unrelated files.
- MSVC was found under Visual Studio Build Tools 18 and loaded through `vcvars64.bat`. `cargo test --lib`: PASS, 65 tests. Focused SQLx integration test `repairs::repair_part_issue_retry_is_idempotent_and_imei_or_legacy_items_are_blocked`: PASS, 1 test.
- Full `cargo test -j 1` after test fixes: PASS, 807 passed, 0 failed, 3 ignored. This includes 65 library tests, 108 architecture tests, 441 integration tests, and 193 unit tests. The ignored tests intentionally touch the real Windows Credential Manager and were not run. Build emitted existing unused-import and dead-code warnings.
- Browser inspection: the local Vite demo used synthetic in-memory fixtures only. Repairs and Reports screens rendered; the legacy-cost warning disabled the new issue action as intended. Reports displayed unavailable-source warnings rather than zero financial totals, and export/print stayed disabled; retry remained unavailable in the demo. At 1280, 390, and 320 px, document width matched viewport width; top navigation controls fit at 1280. Browser console had no errors and observed network entries had no failures or 4xx/5xx responses. This was manual browser inspection, not the Puppeteer smoke suite or a Tauri/SQLite end-to-end test.
- Final browser recheck (2026-11-28): logged into the synthetic demo owner account; navigated between Sales, Repairs, and Reports; verified the undated-cancellation warning, manual date dialog with a blank required field and disabled save until a date is selected, and the legacy-cost guard disabling part issue. At 320, 390, 1280, and 1680 px the document had no horizontal overflow; mobile navigation remained horizontally scrollable to hidden sections. No console errors or failed/4xx/5xx network requests were observed. The manual date dialog was dismissed without saving. Demo server and preview tab were closed afterward. This remains UI-only evidence and does not exercise SQLx or the installed Tauri app.

No work package claims production readiness without the repository's real working-day acceptance.

### Verification addendum (2026-11-30, memory-adjusted Rust run)

- Regression fixes from review: seller repair submissions now send `null` for hidden parts cost so the stored manager value is preserved; cancelled-part cost is redacted with the other cost fields; delivered cancellation refunds include a deposit overpayment; sale invoice edits preserve the original electronic payment wallet when the method is unchanged.
- `npm run typecheck`: PASS.
- `npm run test:unit`: PASS, 308 passed and 0 failed, including the new repair-cost submission tests.
- `npm run build`: PASS. Main JavaScript chunk: 1,029.11 kB. Vite still reports the ineffective dynamic import and the chunk over 500 kB.
- `python scripts/sqlite-reconciliation-test.py`: PASS, 28 tests using temporary synthetic SQLite databases.
- `cargo test --locked -j 1`: PASS with `CARGO_PROFILE_TEST_DEBUG=0`, `CARGO_PROFILE_DEV_DEBUG=0`, and `CARGO_INCREMENTAL=0`; 809 passed, 0 failed, 3 ignored (the Windows Credential Manager tests intentionally touch the real OS store). It ran after explicitly loading the installed Visual Studio 2026 MSVC environment. Rust emitted an unused `NewPhone` import warning and a pre-existing unused integration-test field warning. This is the current-run result; older 2026-11-28 Cargo totals above are historical.
- `cargo build --locked -j 1`: PASS with `CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_INCREMENTAL=0`, using the same Visual Studio 2026 MSVC environment. Rust emitted the unused `NewPhone` import warning.
- Manual browser review used the local Vite demo and synthetic in-memory data. Repairs and the repair-detail modal rendered; opening and closing the modal worked. Reports displayed unavailable-source messaging rather than substituting zero. At 320 by 720, document and body width were both 320 on Repairs and Reports. No console errors or warnings were recorded. This is a browser UI check only; it does not exercise Tauri with SQLx/SQLite from the interface.
- `git diff --check`: PASS. No commit, push, merge, release, or deployment has been made in this addendum.
- The full Rust test suite used temporary test databases; no shop database, installed application, or backup was accessed. No production readiness is claimed. The real working-day parallel acceptance and cash/inventory reconciliation remain required.

### Verification update (2026-11-30)

- Current local branch: `arena/a4478358-system-sales`, tracking `origin/arena/a4478358-system-sales` at the existing reviewed base commit. All feature changes remain unstaged and uncommitted.
- `git diff --check`: PASS, no whitespace errors reported.
- `npm run build`: PASS. The emitted production bundle still has the existing ineffective dynamic-import warning and a 1,028.96 kB main JavaScript chunk warning.
- `npm run test:unit`: PASS, 306 tests, 0 failed.
- `python scripts/sqlite-reconciliation-test.py`: PASS, 28 tests on temporary synthetic SQLite databases.
- `cargo test`: NOT VERIFIED in this run. The first attempt could not find `cl.exe` in the shell. Visual Studio 2026 Build Tools was then loaded explicitly; the full run failed from memory/page-file exhaustion. A single-job retry also failed with rustc/LLVM out of memory. Earlier successful Cargo output above is historical evidence from 2026-11-28, not a pass for this run.
- Browser smoke: NOT RUN in this verification update. The earlier 2026-11-28 manual demo inspection is synthetic UI evidence only, not a Tauri/SQLite end-to-end check.
- The design-system gate scripts listed in `AGENTS.md` are not present under this repository's `scripts/` directory, so no gate pass is claimed.
- Production readiness: NOT ESTABLISHED. Repository acceptance requires a real shop working day alongside the existing process, with drawer and stock reconciled. That acceptance has not been performed.

### Verification addendum (2026-11-30, continuation)

- Rechecked repository state before further work: branch `arena/a4478358-system-sales`, HEAD `1d34c2c9422d9a8ba743b6c007b037e99943088d`, tracking `origin/arena/a4478358-system-sales`; the existing modifications and untracked `public/favicon.svg`, migrations 0056/0057, and `tasks/plan.md` were preserved. No staged or committed changes were made.
- Re-ran `git diff --check`: PASS, no whitespace errors.
- Re-ran `python scripts/sqlite-reconciliation-test.py`: PASS, 28 tests on temporary synthetic SQLite databases.
- Rust/SQLx tests: NOT RUN in this continuation. A fresh resource check showed about 0.9 GB available physical memory, below a reasonable retry condition after the previous full and single-job Rust attempts both failed from rustc/LLVM memory exhaustion. No Cargo pass is claimed for this run; the successful 2026-11-28 Cargo results remain historical only.
- `scripts/demo-smoke.mjs`: NOT RUN. `puppeteer-core` is not installed and the package has no browser-smoke npm script. No dependency or lockfile changes were made to work around this.
- Manual browser check: started the Vite demo on localhost using demo mode, which displays its synthetic-data banner. The Repairs screen rendered synthetic tickets and its damaged-stock register; the Reports screen showed its source-unavailable warnings and kept financial values unavailable instead of substituting zero. At a 320 by 720 viewport, both screens had document and body scroll widths equal to the viewport width. Browser console contained Vite connection debug entries and no observed console errors. No record-changing action was performed. This does not test Tauri, SQLite through the UI, cancellation-date entry, part disposition, or the Puppeteer smoke flow.
- Read-only risk review covered the current migration SQL and the repair issue, disposition, stock, date-correction, and report aggregation paths. The SQL guards and service flow encode the recorded policy for quantity-only parts, append-only dispositions, idempotent request identity, and preserving historical cost/report periods. These observations are code inspection, not execution evidence. Transactional behavior and migration compatibility remain unverified until Rust/SQLx integration tests can run.
- No production readiness is claimed. The required real working-day parallel acceptance with drawer and stock reconciliation remains outstanding.

### Verification addendum (2026-11-30, linked repair delivery regression)

- The focused SQLx test for issuing linked repair parts exposed a real failure at delivery: `StorageUnavailable`. The delivery service wrote the linked inventory cost into `repairs.parts_cost_minor`, while migration 0057 rejected every nonzero aggregate whenever linked issues existed.
- Updated migration 0057 so a delivered or cancelled repair may store a nonzero linked aggregate only when it exactly equals the sum of its append-only issue costs. The cancellation-settlement guard accepts the same exact linked total while still rejecting free-text legacy fields or mismatched costs.
- Focused SQLx regression: `cargo test --locked -j 1 --test integration repairs::repair_part_issue_retry_is_idempotent_and_imei_or_legacy_items_are_blocked`: PASS, 1 test. The test now verifies idempotent issue retry, blocked serial or legacy parts, delivery with linked cost, and net profit.
- Full Rust suite on the final migration and code: `cargo test --locked -j 1`: PASS, 809 passed, 0 failed, 3 ignored. This includes 67 library tests, 108 architecture tests, 441 SQLx integration tests, and 193 unit tests. The three ignored tests intentionally access Windows Credential Manager and were not run. Memory-adjusted profiles were used, with Visual Studio 2026 MSVC loaded. Existing unused import and dead-code warnings remain.
- `cargo build --locked -j 1`: PASS with memory-adjusted profiles and MSVC.
- `npm run test:unit`: PASS, 308 passed, 0 failed.
- `npm run build`: PASS, main JavaScript chunk 1,029.11 kB, with the ineffective dynamic import and over-500 kB bundle warnings.
- `python scripts/sqlite-reconciliation-test.py`: PASS, 28 tests against temporary synthetic SQLite databases.
- Browser evidence remains the manual synthetic Vite demo check recorded above. It does not exercise Tauri with SQLite through the UI. No real shop database, installed app, or backup was used.
- `git diff --check`: PASS. The worktree remains uncommitted at the time this entry was written. No release or deployment was made.
- Production readiness remains unestablished. The actual working-day parallel acceptance and reconciliation of cash and inventory remain required.

### Local Windows installer build (2026-11-30)

- Bumped the application version from 1.0.0 to 1.1.0 in package.json, package-lock.json, src-tauri/Cargo.toml, src-tauri/Cargo.lock, and src-tauri/tauri.conf.json. Updated the release notes for the new features.
- `npm run tauri -- build --bundles nsis`: PASS. Windows x64 NSIS installer built from source commit `6595b33a3e092d74982c305707a7a8ed099ae44f` with local version metadata changes. Tauri downloaded NSIS and verified its checksum. The build ran with one Cargo job and reduced release debug information; it took 42 minutes 23 seconds.
- Artifact: `src-tauri/target/release/bundle/nsis/Mobile Shop System_1.1.0_x64-setup.exe`, 4,735,605 bytes. The executable metadata reports product and file version 1.1.0. SHA-256: `36AB6DBB7992F013EB8A8E1F0C7B7CE5C5BC3628C2000CEF2D388C7590F47168`.
- The installer is unsigned. It was not launched or installed. No shop database, installed app, backup, or real shop data was accessed. The installer is local and unpublished; no tag or GitHub release was created.
- This package is the normal application build, not the in-memory demo. The required real working day alongside the existing process and zero-difference cash and inventory reconciliation remain outstanding, so production use is not approved by this verification.

### Verification addendum (2026-11-30, event-date sales profit and v1.1.1)

- Added a separate event-date merchandise gross-profit result to the Reports screen. Net sales subtract recorded refunds and cancellations; gross profit restores cost for intact returns and cancellations. Damaged returns do not restore cost. The result remains explicitly estimated and separate from reconciled net profit because the screen cannot prove cash or stock reconciliation.
- Added the matching synthetic unit cases, including the supplied example: original sales 227,145.00 EGP, original cost 153,935.64 EGP, cancellations 15,930.00 EGP, cancellation cost 1,225.20 EGP. The event formula returns net sales 211,215.00 EGP and merchandise gross profit 58,504.56 EGP. This is not net profit or a production-approved financial report.
- The in-memory demo backend now serves synthetic financial-event totals. `npm run build:demo`: PASS. Manual browser check at 1280 by 800 opened Reports and the November month tab; the event result rendered, browser console had no observed errors, and the synthetic month showed 9,950.00 EGP sales, 8,590.00 EGP cost, 1,360.00 EGP estimated gross profit, and zero cancellation events. The supplied cancellation arithmetic is covered by a unit test; the browser scenario itself did not create a cancellation.
- `npm run test:unit`: PASS, 310 passed, 0 failed.
- `npm run build`: PASS. The production JavaScript main chunk is 1,030.65 kB. Existing ineffective dynamic import and over-500 kB chunk warnings remain.
- `python scripts/sqlite-reconciliation-test.py`: PASS, 28 tests on temporary synthetic SQLite databases.
- `cargo test --locked -j 1`: PASS, 809 passed, 0 failed, 3 ignored. Breakdown: 67 library, 108 architecture, 441 SQLx integration, 193 additional unit tests. The ignored tests touch the real Windows Credential Manager and were not run. Test profile used debug 0, incremental false, codegen units 16, one Cargo job, MSVC. Existing unused import and dead-code warnings remain.
- `npm run tauri -- build --bundles nsis`: PASS, Windows x64 installer v1.1.1. Cargo release was built with MSVC, LTO disabled, 8 codegen units, debug 0, incremental false and one Cargo job to fit available memory. Build completed in 44 minutes 22 seconds and emitted an unused-import warning from `src/services/inventory/stock.rs`.
- Artifact: `src-tauri/target/release/bundle/nsis/Mobile Shop System_1.1.1_x64-setup.exe`, 4,845,252 bytes. Product and file versions are both 1.1.1. SHA-256: `259AB80D822BAB0BC5CA0190EC4931278F7E429E5EE267B3C43CA54772BF1BF1`. Authenticode status: NotSigned. Version-specific checksum and build information sidecars are next to the installer.
- `git diff --check`: PASS, no whitespace errors. The report code, tests, demo backend, version metadata, release notes and this record remain local and uncommitted. The installer was not launched or installed. No commit, push, merge, tag, release or deployment was performed.
- No production readiness is claimed. The policy-required real working day alongside the existing system, followed by cash and inventory reconciliation, has not happened. The browser check used synthetic demo data and did not prove Tauri plus SQLite end to end.

### Verification addendum (2026-11-30, report diagnosis and v1.1.2)

- Root cause: `reportAvailability` marks the historical analysis incomplete whenever comparison windows contain returns or cancellations. The event date gross profit is intentionally a separate card and does not feed the legacy month and day analytics, so the generic alert remained even when the event card computed a result.
- The Reports screen now lists each concrete blocker separately. For reversal windows it explains that historical analytics do not distribute their effect by event date and points to the separate merchandise gross profit result. It still hides the legacy totals and keeps print, export and summary actions guarded.
- Added one focused unit case for exact blocker reporting. `node --test src/screens/reports/report-availability.test.ts`: PASS, 12 passed, 0 failed. `npm run build`: PASS. The build reported the existing ineffective dynamic import and main JavaScript chunk warning at 1,031.87 kB.
- The attached encrypted backup was copied to a temporary directory. A local decrypt and manifest hash check succeeded, `PRAGMA integrity_check` returned `ok`, and `PRAGMA foreign_key_check` returned no rows. The backup predates the figures pasted in chat, so it does not confirm the exact cancellation count or amounts in that later report. Temporary plaintext data was used only locally.
- Browser reproduction at 1280 by 800: the demo UI received the backup month event aggregates through a temporary browser IPC override and displayed the cancellation specific explanation and event date gross profit. Other demo endpoints remained synthetic. No console errors were observed. This is not a full Tauri plus SQLite browser test.
- `cargo run --example verify_user_backup` was started to use the official Rust backup reader, but canceled before completion because Cargo began a lengthy second build of the application library. The independent local format and hash validation completed; no claim is made that the Rust example completed.
- `npm run tauri -- build --bundles nsis`: PASS, installer v1.1.2. Release profile used one Cargo job, LTO disabled, 8 codegen units, debug 0 and incremental false. Product and file versions are 1.1.2. The installer is unsigned and was not installed or launched.
- Installer: `src-tauri/target/release/bundle/nsis/Mobile Shop System_1.1.2_x64-setup.exe`, 4,838,416 bytes. SHA-256: `B21C39136AEFF3BFB659C7A0AD615469F11D058F3B29F1DCA643736AF51A0FCD`. Version specific build information and checksum sidecars are beside it.
- The design system gate scripts listed in the supplied AGENTS instructions are not present in this repository, so they were not run. No Rust test suite was rerun because this change only touched frontend report diagnostics and the build compiled the Rust release target.
- Work remains local and uncommitted. No commit, push, merge, release or deployment was performed. The policy required real workday in parallel with cash and inventory reconciliation remains unmet; no production readiness is claimed.

### Verification addendum (2026-12-01, event-date reports and local v1.1.3 build)

- Preserved the current branch `arena/a4478358-system-sales`, HEAD `6595b33a3e092d74982c305707a7a8ed099ae44f`, and all existing local modifications. No staging or commit was created.
- Read-only review by the stronger Codex model found four defects across two reviews: outputs could read the wrong period, pending requests could leave legacy values exportable, reversal warnings could miss selected-period events, and unrelated auxiliary failures could discard a valid event summary. These were fixed and re-reviewed; the final scoped review reported no remaining blockers. Review links are in the conversation.
- Report changes: sale and cancellation totals/costs are sourced independently by event date; intact returns restore cost while damaged returns do not; each day and month retains its own validated event result; wallet fees are added at operation creation and subtracted at void time through a manager-only read command. Legacy charts/breakdowns/outputs remain blocked when selected or comparison periods include reversals. SQLite integration coverage verifies operation-date and void-date wallet fee rows.
- `npm run test:unit`: PASS, 312 tests, 0 failed. `npm run build`: PASS; existing ineffective dynamic import warning and 1,034.54 kB main JavaScript chunk warning remain. `git diff --check`: PASS.
- Rust/SQLx: the most recent complete `cargo test` exited 1. Its architecture suite passed 108 tests; integration suite passed 440, failed 1, and ignored 3. The one failure, `repairs::undated_cancellation_is_excluded_until_owner_records_its_date`, was a test window anchored to actual current time while selecting noon; it was corrected to assert the audit timestamp against correction-request time. The corrected test then passed alone (1 passed). The complete Rust suite was not rerun after that test-only correction, so no full-suite pass is claimed. The focused wallet fee integration also passed (1 passed).
- `npm run tauri -- build --bundles nsis`: PASS for local version 1.1.3 using one Cargo job, LTO disabled, 8 codegen units, debug 0, incremental disabled. Installer: `src-tauri/target/release/bundle/nsis/Mobile Shop System_1.1.3_x64-setup.exe`, 4,844,314 bytes, SHA-256 `BBDC945EA7A053BFA38C50775B86233497201F9F4CE68B6CD877732347B48D01`. Product/file versions are 1.1.3. It is unsigned and was not installed or launched.
- Browser verification was attempted via the available computer-use interface, but its state reported no browsers and `The browser access host is unavailable`. The locally started Vite demo was stopped afterward. The installed app window was left untouched. No current-turn backup, shop database, or private data was accessed.
- Work remains local and uncommitted. No commit, push, merge, publication, or deployment was performed. Production acceptance still requires a real workday alongside the existing system, then cash and inventory reconciliation; this build is not declared production-ready.

### Verification addendum (2026-12-01, final report cards and rebuilt v1.1.3)

- Kept all source changes local and uncommitted. After adjusting the report event result into the familiar KPI-card layout, `npm run test:unit` passed 312/312 and `npm run build` passed. The frontend build still prints the ineffective dynamic import warning and a 1,035.60 kB main JavaScript chunk warning.
- Rebuilt the Windows x64 NSIS installer under initialized MSVC 14.51.36231, Rust 1.98.1, one Cargo job, LTO disabled, 8 codegen units, debug 0 and incremental disabled. `npm run tauri -- build --bundles nsis` passed in 16m31s. The output was independently checked as ProductVersion/FileVersion 1.1.3, 4,853,125 bytes, Authenticode NotSigned. SHA-256: 9A392DB9C235772BC93F2E1AB2D37A44FDC6E6FDFDAB4C27E7DB7D8D0099BDE0. Version-specific `BUILD-INFO-1.1.3.txt` and `SHA256SUMS-1.1.3.txt` were written beside the installer.
- `cargo test --locked -j 1`: PASS, 809 passed, 0 failed, 3 ignored (the ignored tests touch the real Windows Credential Manager). Breakdown: 67 library, 108 architecture, 441 SQLx integration, 193 unit. Existing unused import and dead-code warnings remain.
- `git diff --check`: PASS; Git printed only its line-ending conversion notices. The browser tools are unavailable in this session (`preview_status` reports `available=false`; browse relay returned Access denied), so the synthetic browser demo was not exercised in this final round. No app was installed or launched and no real shop database or backup was accessed.
- No commit, push, merge, publication or deployment was performed. Production acceptance still requires a full workday alongside the current system followed by cash and inventory reconciliation; this local installer is not declared production-ready.

### Verification addendum (2026-12-01, backup reconciliation and event-ledger export)

- Inspected the supplied encrypted MSB1 backup read-only in memory with the password provided in chat. The encrypted original was left untouched; no plaintext database was written to disk. For the inspected month in Cairo local time, the existing event totals and the new typed-detail query matched across original sales, returns, and cancellations (redacted local counts and totals). The typed query returned matching document/line/payment/allocation rows; document counts and amounts reconciled exactly to the event totals, with recorded payment rows, recorded return-to-original payment allocation, and no document-level tender-total differences. This does not reconcile drawer cash or physical inventory.
- Root cause confirmed for the report suppression: the backup has real return/cancellation events, and the legacy report readiness gate hid reversal-sensitive breakdowns and export when those events existed. The selected month is far below the 5,000-row history limit, so that limit did not explain this backup's failure.
- Added manager-only event detail retrieval with separate document, line, tender, and refund-allocation rows to prevent join fan-out. CSV export now uses the validated month event result and includes the dated event ledger and invoice-level line/tender differences; it does not silently substitute the legacy history report. The user-facing legacy breakdowns remain labeled as not reconciled where their source cannot support event-date attribution.
- Follow-up UI change: the same independently loaded and total-validated document/line/payment ledger is now visible in both daily and monthly reports under the summary, with an expandable table and a clear note that document totals and their detail rows are not additive. A failed or mismatched detail source is shown as an error with retry, not an empty or zero-valued table.
- `npm run test:unit`: PASS, 312 tests. Focused SQLx integration tests for over-5,000 sales with event details and manager/period authorization: PASS, 1 test each. These were not a full Rust suite rerun.
- `npm run build`: PASS as part of Tauri's production build. Vite reported an ineffective dynamic import warning and a 1,052.69 kB main JavaScript chunk warning.
- `cargo check --bin mobile-shop-system`: PASS. Final `npm exec tauri -- build --no-bundle`: PASS in 14m48s; executable `src-tauri/target/release/mobile-shop-system.exe` has ProductVersion/FileVersion 1.1.3. No installer was bundled, and the executable was not launched or installed.
- Browser verification used the already-running Vite demo with synthetic, in-memory sale/return/cancellation records. Summary values were zero after exact reversals, the dated summary remained visible, the daily and monthly on-screen ledgers each rendered 12 synthetic rows, and the event-ledger export was enabled. The downloaded synthetic CSV contained linked documents and details without a line/tender difference. Screenshot and CSV are in the local browser-artifact/download folders; this did not run the Tauri UI against SQLite.
- `git diff --check`: PASS. All changes remain local and uncommitted; no reset, commit, push, merge, publication, or deployment occurred. Production readiness remains unestablished until a real workday is run alongside the current system and cash and inventory are reconciled.

## خطة دفعة تعديلات 2026-12-02

### الهدف

تنفيذ طلبات واجهة المرتجع والصيانة والمخزون والهواتف والتقارير في دفعة واحدة، ثم بناء ملف محمول مرة واحدة. يبدأ التشخيص من مشكلة بطء استلام جهاز الصيانة، وتستخدم كل معاينة أو تجربة قاعدة بيانات اصطناعية ومعرّف تطبيق منفصل حتى لا تصل إلى قاعدة المحل.

### ما كشفته مراجعة المصدر

- قائمة فواتير المرتجع تطلب 20 سجلًا فقط، مع شريط قصير بارتفاع 88 بكسل. حقل السبب موجود لكنه يأتي بعد جدول بنود الفاتورة، ولذلك قد يختفي أسفل مساحة النافذة.
- شاشة الصيانة بها أصلًا أزرار أعطال سريعة، وخيار التسليم والتحصيل عند الاستلام، وإجراء لتسليم التذكرة، وزر لفتح تذاكر تسوية القطع. الخطة ستوضح هذه الإجراءات وتختبر المسارات الموجودة قبل إضافة مسار مكرر.
- الموعد الافتراضي في نموذج الصيانة «بكرة». يحتاج التحويل إلى تاريخ فعلي مع اختيارات اليوم وبكرة والتقويم، مع التحقق من طريقة حفظ due_label الحالية قبل تقرير الحاجة إلى ترحيل.
- الجرد بالعدد وتسوية الجرد موجودان داخل شاشة المخزن. نقل الشاشة يعيد استخدام المكوّنات والصلاحيات نفسها في شاشة الهواتف.
- نموذج تعديل الصنف الحالي يعرض مجموعة محدودة من الاسم والتصنيف والباركود والسعر وحالة الوحدة. نافذة تعديل الهاتف الحالي مخصصة لإدخال IMEI فقط.
- التقرير اليومي يجمع البضاعة في بند واحد، ويفصل إيراد صيانة الهاردوير والسوفت وير والعمولات. ملخص الحركات الجديد لا يملك بعد أبعاد التصنيف اللازمة لتقسيم الهاتف والإكسسوار.

### قرارات التنفيذ المبدئية

- قياس زمن حفظ تذكرة الصيانة وتقسيمه إلى استدعاء الواجهة الخلفية، المعاملة، تحديث الملخص، وإعادة العرض قبل أي تحسين أداء.
- حفظ سبب المرتجع في موضع ظاهر قريب من اختيار الفاتورة، وإتاحة كل الفواتير القابلة للمرتجع عبر بحث وقائمة قابلة للتمرير أو صفحات، من دون تحميل سجل كامل غير محدود دفعة واحدة.
- جعل سجل الحركات هو مصدر تقسيم المبيعات اليومي. تعرض حركات البيع والمرتجع والإلغاء في تاريخها، وتظهر تسويات الخصم أو الزيادة على مستوى الفاتورة كبند منفصل إذا لم يمكن توزيعها على الأصناف دون اختراع مبلغ.
- فصل ربح الأجهزة والإكسسوارات حسب تصنيف الصنف، وفصل الهاردوير والسوفت وير والخدمات والعمولات حسب مصدرها. تبقى القيمة المجهولة غير معروضة كصفر.
- تعديل بيانات التعريف والأسعار من نماذج التعديل. تغيير كمية المخزون أو تكلفة تاريخية لا يتم بالكتابة فوق السجل، بل بحركة مخزنية موثقة.
- تقديم الملخص اليومي أولًا، ونقل بطاقة المستخدم إلى أقصى يمين شريط العنوان.
- لا يستخدم الاختبار حساب المحل أو ملف النسخة الاحتياطية. ولا يثبت نجاح المطابقة الاصطناعي جاهزية الإنتاج.

### حزم العمل وبوابات القبول

1. **تجهيز بيئة تحقق معزولة وتشخيص تعليق الاستلام.** تحديد الأمر والمرحلة التي تسبب الانتظار، إعادة الحالة ببيانات صيانة اصطناعية، ثم إصلاح عنق الزجاجة وإثبات أن حفظًا واحدًا ينشئ تذكرة واحدة ويعيد التحكم برسالة واضحة.
2. **إصلاح واجهة المرتجع.** تمرير أو تصفح جميع الفواتير القابلة للمرتجع، مع استمرار البحث؛ إبراز سبب المرتجع قبل منطقة البنود الطويلة وإظهار السبب المحفوظ في سجل العملية.
3. **تسهيل مسار الصيانة والتسويات.** تحديد الوجهة الواضحة لكل تذكرة معلقة، وفتح التذكرة المحددة مباشرة وحفظ مصير كل قطعة بالدليل؛ إضافة إجراء سريع ينقل التذكرة من الاستلام إلى «جاهز للتسليم» فقط، دون إغلاقها أو تسجيل تحصيل.
4. **تحديث نموذج الاستلام.** جعل اليوم هو الموعد الافتراضي، مع اختيارات صريحة لليوم وبكرة وتاريخ من التقويم؛ دعم إضافة أعطال متكررة كأزرار؛ وفصل اختيار العطل عن حفظ التذكرة لمنع الحفظ غير المقصود.
5. **نقل الجرد إلى الهواتف.** نقل مدخل الجرد ومكوناته إلى قسم الهواتف وإزالتها من المخزن، مع بقاء الأعداد والصلاحيات وتسوية الفروقات نفسها.
6. **توسيع التعديل في المخزون والهواتف.** فتح كل حقول تعريف الصنف القابلة للتعديل؛ وإضافة إجراء تعديل بجوار كل وحدة هاتف لتحديث حقولها المسموح بها مع تحقق IMEI الفريد وحماية الأجهزة المباعة والتكلفة التاريخية.
7. **تفصيل التقرير اليومي حسب نوع العملية والصنف.** تقسيم أجهزة الهاتف والإكسسوارات، وإظهار مبلغ البيع والربح لكل قسم؛ فصل الصيانة والسوفت وير والخدمات والعمولات والمصروفات؛ وإظهار المصدر أو الفرق غير الموزع بوضوح.
8. **إعادة موضع بطاقة المستخدم.** تثبيت بطاقة المستخدم في أقصى يمين شريط العنوان مع اختبار RTL والعرض الضيق.
9. **مراجعة موحدة ثم بناء واحد.** اختبارات وحدات لكل قرار، تكامل SQLite اصطناعي لتوزيع الخصم/الزيادة والمرتجعات والإلغاء عبر الفترات، تجربة متصفح على نسخة demo، مراجعة diff، ثم بناء Tauri المحمول مرة واحدة.

### أسئلة مفتوحة قبل إكمال السلوك

- هل الأعطال المضافة تصبح أزرارًا محفوظة تظهر دائمًا في كل تذكرة، أم إضافات مؤقتة للتذكرة الحالية فقط؟
- **قرارات المستخدم:** الإجراء السريع من مرحلة الاستلام ينقل التذكرة إلى «جاهز للتسليم» فقط، ولا يسجل تحصيلًا ولا يغلق التذكرة. الأعطال الجديدة تحفظ كأزرار قابلة لإعادة الاستخدام. تعديل الكمية أو التكلفة يتم بحركة مخزنية موثقة، ولا يمحو السجل السابق.
- عند قول «تعديل كل التفاصيل»، سأفصل البيانات الوصفية عن سجل المخزون: هل هذا مناسب، بحيث تعدّل الاسم والتصنيف والباركود والسعر والتفاصيل، بينما الكمية والتكلفة تمر من حركة مخزنية موثقة؟

### الترتيب والاعتماد

الترتيب: عزل قاعدة التطوير وتشخيص التجمّد، ثم مسارات المرتجع والصيانة، ثم الجرد والتعديل، ثم تجميع التقرير، ثم اتجاه شريط العنوان، ثم التحقق والبناء. الأعطال المخصصة تضاف لقائمة محفوظة من الإعدادات أو واجهة إدارة واضحة، والضغط عليها يضيفها لمسودة التذكرة ولا يحفظ التذكرة تلقائيًا. تعديل الكمية أو التكلفة ينشئ حركة لها سبب ووقت ومنفذ العملية، ولا يعيد كتابة حركة سابقة. التعديل المرتبط بتصنيف مبيعات الصنف قد يحتاج تحديث استعلام وواجهة API؛ وأي قيمة تكلفة أو تصنيف ناقص ستظل معلّمة بأنها غير محسومة. شرط يوم العمل الموازي ومطابقة النقدية والمخزون يظل شرط اعتماد تشغيل منفصلًا.

### سجل الإكمال والتحقق (2026-12-02)

- اكتمل بناء واجهة الإنتاج ضمن أمر Tauri: `npm run tauri -- build --no-bundle`. نجح `vue-tsc` وVite حوّل 537 وحدة. تحذيرات Vite بقيت: استيراد ديناميكي غير فعّال في `src/api/inventory.ts`، وحزمة JS رئيسية 1,073.80 kB، وتنبيه زمن إضافات التحويل.
- نجح بناء Tauri لوضع release بعد تشغيله في Visual Studio Developer Command Prompt (MSVC 14.51.36231). خرج الملف التنفيذي المحمول فقط، دون مثبت: `src-tauri/target/release/mobile-shop-system.exe`. ProductVersion وFileVersion كلاهما 1.1.4؛ الحجم 13,052,416 بايت؛ SHA-256: `251510EE879AA9601306F1102E688D2AE5173EF93087C36921320178F451D441`. لم يُشغّل الملف التنفيذي ولم يُثبّت.
- تحقق TypeScript ناجح (`npm run typecheck`)، واختبارات الواجهة ناجحة 314/314 (`npm run test:unit`). اختبار SQLite المحدد لوجود أكثر من 5,000 عملية بيع مع استرجاعات نجح 1/1؛ لم تُشغّل مجموعة Rust كاملة.
- معاينة المتصفح استعملت demo اصطناعيًا محليًا. ظهر ملخص التقرير قبل التفاصيل وتقسيم النشاط؛ الفترة المعروضة بلا عمليات اصطناعية، لذلك كانت الأصفار صحيحة لتلك الفترة. توجد معاينة سابقة منفصلة لصفوف حدث اصطناعية وتصدير CSV. اختبار `scripts/demo-smoke.mjs` لم يكتمل في جولة سابقة لغياب ملف Chromium التنفيذي (`ENOENT`)، فلا أعتبره ناجحًا.
- `git diff --check` لم يجد أخطاء مسافات؛ Git طبع تنبيهات تحويل LF إلى CRLF فقط. تغييرات المشروع ما زالت محلية وغير committed.
- تشخيص تجمد استلام الصيانة بقي غير محسوم: لم يُقَس زمن المعاملة في إعادة إنتاج مستقلة ولم يثبت بعد أنه غير متكرر. لم تُفتح قاعدة المحل أو النسخة الاحتياطية في هذه الجولة، ولم يُشغّل الملف التنفيذي عليها.
- كل التحقق أعلاه تطويري واصطناعي. لم يحدث يوم تشغيل موازٍ ولا مطابقة درج النقد والمخزون، لذلك لا يثبت الجاهزية للإنتاج.

### سجل بناء المثبّت (2026-12-03، الإصدار 1.1.4)

- نجحت اختبارات الواجهة: 317 ناجحًا، 0 فشل. شُغلت قبل إصلاحي الترجمة الموضحين أدناه.
- نجح `vue-tsc` وبناء Vite ضمن أمر Tauri بعد إضافة استيراد `fmtLong` الناقص في شاشة الصيانة. بقي تحذير الاستيراد الديناميكي غير الفعّال، وتحذير حجم ملف JavaScript الرئيسي: 1,079.96 kB.
- محاولة Tauri الكاملة الأولى توقفت عند نفاد ذاكرة Node أثناء `vue-tsc`. بعد رفع حد ذاكرة Node ظهر خطأ الاستيراد أعلاه. محاولة Tauri اللاحقة وصلت إلى فحص `npm list` ولم تتقدم عدة دقائق، فأوقفتها قبل أن تبدأ التجميع.
- نجح `cargo build --locked --release --bins --features tauri/custom-protocol -j 1` بعد تحميل Visual Studio Build Tools 18 وتهيئة MSVC، مع LTO معطلًا و8 وحدات توليد وتعطيل incremental وتقليل معلومات debug. تطلب البناء 17 دقيقة و39 ثانية. أثناءه صُحّح تمرير معرفي الفاعل والموافقة كمراجع نصية.
- نجح `tauri bundle --bundles nsis`. المثبّت: `src-tauri/target/release/bundle/nsis/Mobile Shop System_1.1.4_x64-setup.exe`، الحجم 4,880,735 بايت، ProductVersion وFileVersion كلاهما 1.1.4، SHA-256: `78D313E7FCFEB72E57A397CD875CA9334E628F2BA0B44EBC1118A13D55375A3B`. حالة التوقيع: NotSigned.
- أضيف ملفا `BUILD-INFO-1.1.4.txt` و`SHA256SUMS-1.1.4.txt` بجانب المثبّت. `git diff --check` نظيف، مع تحذيرات تحويل نهايات الأسطر فقط.
- لم يُثبّت المثبّت أو يُشغّل. لم تُفتح قاعدة المحل أو النسخة الاحتياطية. التغييرات بقيت محلية وغير committed، ولم يحدث push أو merge أو نشر.
- هذا نجاح بناء محلي، وليس قبولًا للإنتاج. شرط يوم العمل الموازي ومطابقة النقدية والمخزون ما زال قائمًا.

### Verification addendum (2026-12-04 continuation, no build)

- Current checkout observed at HEAD `6595b33a3e092d74982c305707a7a8ed099ae44f` on `arena/a4478358-system-sales`, tracking the same `origin` ref. This is newer than the `1d34c2c...` handoff baseline. Existing working-tree edits and the separate `E:\verify-phase0-0058` checkout were left intact; no staging, commit, push, merge, release, deployment, reset, or build was performed in this continuation.
- `npm run test:unit`: PASS, 321 tests, 0 failed, 0 skipped.
- `python scripts/sqlite-reconciliation-test.py`: PASS, 30 tests. The script uses in-memory SQLite databases and synthetic fixtures.
- `npm run typecheck`: PASS (`vue-tsc --noEmit`, exit 0).
- Browser demo: started Vite in demo mode at `127.0.0.1:5173` without a build. Signed in as the synthetic seller, loaded the repairs screen, opened and dismissed the undated-cancellation review modal, and loaded the mobile companion screen. No console errors were reported in the inspected snapshots. The mobile demo connection count briefly changed from one to two after activating its test-screen control, then returned to one. Navigation to the sales screen timed out twice in the preview automation, so the rest of the browser smoke flow is incomplete. The tab and local Vite server were closed afterward. This did not exercise Tauri with SQLite.
- `cargo test` and other Cargo commands were not run: available physical memory was about 0.78 GB, prior Rust attempts had failed from memory exhaustion, and this continuation was explicitly limited to no-build verification.
- Source spot-check: migration 0058 stores one append-only historical parts attestation per repair, requires nonblank evidence, and has update/delete blocking triggers. Its service path requires manager permission and sensitive owner approval, rejects repairs with inventory-linked part issues, audits the attestation, and does not change stock. This is a targeted source review, not a full review of the working diff. Rust/SQLx behavior for these changes remains unverified.
- All checks remain synthetic or local. The required real workday alongside the current system followed by cash and inventory reconciliation is still outstanding; no production readiness is claimed.
