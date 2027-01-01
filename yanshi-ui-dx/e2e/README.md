# YanShi Dioxus UI Playwright E2E

Browser smoke & lifecycle specs for `yanshi-ui-dx` (Dioxus 0.7 WASM) served under strict zero-eval CSP at `/ui/*`.

## Specs

- `studio.spec.ts` — gateway `/` → `/ui/studio`, desktop `/` → `/ui/notebooks` & `/ui-dx/*` → `/ui/*` redirects, strict CSP verification (zero violations), DAG canvas rendering, preset switching, `/ui/app`, and `/ui/diagnostics`.
- `notebooks.spec.ts` — `/ui/notebooks` lifecycle: create notebook, rename inline, ingest pasted source, browse chunk reader, BM25 search, lossless `raw_text` source edit, delete notebook.
- `runs-new.spec.ts` — `/ui/runs/new` workflow submission, live run ID receipt, and API token non-persistence.
- `harness-sessions.spec.ts` — `/ui/harness/sessions/new` submission → detail view, and `/ui/harness/sessions` tenant-scoped list navigation.
- `workspace.spec.ts` covers the notebook toolbar and creation dialog, model
  recovery, passage links, output parameters, interrupted streams, retry and
  switching notebooks with an outstanding request. The batch preview test
  needs `E2E_MOCK_MODEL` and the Mock provider response in the CI workflow.
  The citation, plan and error cases supply specific API responses while
  reading real ingested passages.

## Local Usage

```bash
# 1. Build the Dioxus 0.7 WASM bundle
./yanshi-ui-dx/scripts/build.sh

# 2. Start either yanshi-server (Postgres) or zero-DB yanshi-studio --web
cargo run --manifest-path yanshi-desktop/Cargo.toml -- --web 127.0.0.1:18080

# 3. Install Playwright once and run the suite
cd yanshi-ui-dx/e2e
npm install
npx playwright install chromium
E2E_DESKTOP=1 BASE_URL=http://127.0.0.1:18080 npm run e2e
```

For gateway tests, omit `E2E_DESKTOP` and use port 8080. Set
`E2E_HARNESS_ROOT` to an existing test directory permitted by the local
gateway's `YANSHI_GATEWAY_PATH_ROOTS`. CI uses `/tmp` for this fixture.

CI runs this suite nightly and via `workflow_dispatch` in [`.github/workflows/ui-e2e.yml`](../../.github/workflows/ui-e2e.yml).

## Packaged macOS check

Build with `./scripts/install_desktop.sh --dest "$(mktemp -d)"`. Run the
installed executable from outside the checkout with an isolated
`YANSHI_RUN_DIR`, no `YANSHI_UI_DIR` or `YANSHI_DX_UI_DIR`, and the generated
`yanshi-ui-dx/dist/public` directory temporarily moved aside. Restore the
directory afterwards. Opening a deep link, loading the JavaScript, WASM and
CSS, and opening an existing notebook must all succeed. Running only
`--web` misses the Tauri asset resolver.

The 2027-01-01 run used YanShi 0.1.0, Tauri 2.12.5, Dioxus 0.7.10 and dx
0.7.12 on macOS. Both desktop web mode and the PostgreSQL gateway passed all
10 Chromium cases. The native window restored the notebook, cited answer and
two outputs at 960 × 640. Citation lookup, quiz scoring, card flipping and
keyboard navigation worked in WKWebView. The ZIP was downloaded through the
same process's loopback UI and verified with `unzip -t`. The study data and
model replies are fixtures. See the [workspace and workflow screenshots](../../docs/WEB_UI.md#working-in-a-notebook).
