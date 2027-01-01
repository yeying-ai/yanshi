import { expect, test } from '@playwright/test';

test('notebook toolbar fits 1120px and hides connection details', async ({ page }) => {
  await page.setViewportSize({ width: 1120, height: 720 });
  await page.goto('/ui/notebooks');
  const bar = page.getByTestId('notebook-toolbar');
  await expect(bar).toBeVisible({ timeout: 6000 });
  expect((await bar.boundingBox())?.height).toBeLessThan(60);
  await expect(page.getByTestId('nb-tenant-input')).toBeHidden();
  await page.getByTestId('nb-options').click();
  await expect(page.getByTestId('nb-tenant-input')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByTestId('nb-tenant-input')).toBeHidden();
});

test('two jobs finish, even if SSE is interrupted, and native previews work', async ({ page }) => {
  const model = process.env.E2E_MOCK_MODEL;
  test.skip(!model, 'Requires a configured mock provider');
  const ui = (id: string) => page.getByTestId(id);
  await page.goto('/ui/notebooks');
  await ui('nb-options').click();
  await ui('nb-tenant-input').fill('e2e-combo-' + Date.now());
  await ui('new-notebook-title-input').fill('实验记录');
  await ui('create-notebook-btn').click();
  await ui('source-title-input').fill('潮汐观测');
  await ui('source-text-input').fill('春分期间，塞文河涌潮的潮差可以达到十五米。');
  await ui('ingest-source-submit-btn').click();
  await expect(ui('sources-scope-summary')).toContainText('1/1');
  await ui('nb-model-input').fill(model!);
  await page.keyboard.press('Escape');
  await page.route('**/runs/*/events', route => route.abort());
  let batches = 0;
  page.on('request', request => {
    if (request.url().endsWith('/generate-batch')) batches++;
  });
  await ui('generator-batch-check-flashcards').click();
  await ui('generator-batch-check-quiz').click();
  await ui('studio-batch-launch-btn').click();
  await expect(ui('tracked-generator-runs').getByText('已完成')).toHaveCount(2, { timeout: 20000 });
  await expect(page.locator('[data-testid^="artifact-card-"]')).toHaveCount(2);
  await expect(ui('interactive-flashcards')).toBeVisible();
  await ui('quiz-q0-opt1').click();
  await expect(ui('quiz-score-banner')).toContainText(/1\s*\/\s*1/);
  expect(batches).toBe(1);
  await page.reload();
  await expect(ui('interactive-quiz')).toBeVisible();
  await expect(ui('interactive-flashcards')).toBeVisible();
});

test('workflow editor scopes parallel outputs, cancels cleanly and preserves budget', async ({ page }) => {
  const ui = (id: string) => page.getByTestId(id);
  await page.goto('/ui/notebooks');
  await ui('nb-options').click();
  await ui('nb-tenant-input').fill('e2e-edit-' + Date.now());
  await ui('nb-cost-limit-input').fill('2');
  await ui('new-notebook-title-input').fill('组会');
  await ui('create-notebook-btn').click();
  const ids: string[] = [];
  for (const title of ['实验报告', '访谈录音转写', '无关记录']) {
    if (ids.length) await ui('add-source').click();
    await ui('source-title-input').fill(title);
    await ui('source-text-input').fill(title + '。窗口大小从 10 秒改为 30 秒。');
    await ui('ingest-source-submit-btn').click();
    await expect(ui('sources-scope-summary')).toContainText((ids.length + 1) + '/' + (ids.length + 1));
    const row = page.locator('[data-testid^="source-checkbox-"]');
    const all = await row.evaluateAll(els => els.map(el => el.getAttribute('data-testid')!.slice('source-checkbox-'.length)));
    ids.push(all.find(id => !ids.includes(id))!);
  }
  await ui('nb-model-input').fill('demo');
  await page.keyboard.press('Escape');
  await page.route('**/notebooks/*/plan', route => route.fulfill({ json: {
    items: [{ kind: 'slides', params: { slides: 5 } }, { kind: 'audio_overview', params: { minutes: 10 } }],
  } }));
  await ui('studio-plan-goal-input').fill('10 分钟组会分享');
  await ui('studio-plan-submit-btn').click();
  await expect(ui('studio-plan-result')).toBeVisible();
  await ui('source-checkbox-' + ids[2]).click();
  await expect(ui('studio-plan-result')).toHaveCount(0);
  await ui('studio-plan-submit-btn').click();
  let submissions = 0;
  await page.route('**/notebooks/*/generate-batch', route => {
    submissions++;
    return route.fulfill({ json: { runs: [] } });
  });
  await ui('edit-plan-workflow').click();
  await expect(ui('workflow-sources')).not.toContainText('无关记录');
  await expect(ui('workflow-graph-canvas')).toBeVisible();
  await ui('generator-slides-field-slides').fill('8');
  await ui('cancel-workflow').click();
  expect(submissions).toBe(0);
  await ui('edit-plan-workflow').click();
  await expect(ui('generator-slides-field-slides')).toHaveValue('5');
  await ui('generator-slides-field-slides').fill('9');
  const sent = page.waitForRequest('**/notebooks/*/generate-batch');
  await ui('run-workflow').click();
  const request = (await sent).postDataJSON();
  expect(request.source_ids.sort()).toEqual(ids.slice(0, 2).sort());
  expect(request.model).toBe('demo');
  expect(request.cost_limit_usd).toBe(2);
  expect(request.items).toEqual([
    { kind: 'slides', params: { slides: 9 } },
    { kind: 'audio_overview', params: { minutes: 10 } },
  ]);
  await expect(ui('notebook-workflow')).toHaveCount(0);
  expect(submissions).toBe(1);
});

test('create stays focused and model setup preserves the question and sources', async ({ page }) => {
  const ui = (id: string) => page.getByTestId(id);
  await page.setViewportSize({ width: 960, height: 640 });
  await page.goto('/ui/notebooks');
  await ui('nb-options').click();
  await ui('nb-tenant-input').fill('e2e-start-' + Date.now());
  await page.keyboard.press('Escape');
  await ui('nb-new').click();
  await expect(ui('new-notebook-title-input')).toBeVisible();
  await expect(ui('nb-tenant-input')).toHaveCount(0);
  await expect(ui('nb-cost-limit-input')).toHaveCount(0);
  await ui('new-notebook-title-input').fill('实验记录');
  await ui('create-notebook-btn').click();
  await ui('source-title-input').fill('观察报告');
  await ui('source-text-input').fill('春分期间，塞文河涌潮的潮差可以达到十五米。');
  await ui('ingest-source-submit-btn').click();
  await expect(ui('sources-scope-summary')).toContainText('1/1');
  await ui('studio-plan-goal-input').fill('十分钟分享');
  const question = '塞文河涌潮的潮差是多少？';
  await ui('notebook-ask-input').fill(question);
  await page.route('**/notebooks/*/ask', route => route.fulfill({
    status: 400, json: { error: { message: 'choose YANSHI_GENERATE_MODEL or specify model' } },
  }), { times: 1 });
  await ui('notebook-ask-submit-btn').click();
  await expect(ui('notebook-error-banner')).toContainText('请先选择模型');
  await expect(ui('notebook-error-banner')).not.toContainText('YANSHI_GENERATE_MODEL');
  await ui('nb-model-settings').click();
  await expect(ui('model-config-drawer')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(ui('notebook-ask-input')).toHaveValue(question);
  await expect(ui('studio-plan-goal-input')).toHaveValue('十分钟分享');
  await expect(ui('sources-scope-summary')).toContainText('1/1');
  // The fixed quiz mock does not know this source's UUID. Link a sample
  // answer to a real chunk, then read the passage through the backend.
  const checkbox = page.locator('[data-testid^="source-checkbox-"]').first();
  const source = (await checkbox.getAttribute('data-testid'))!.slice('source-checkbox-'.length);
  await page.route('**/notebooks/*/ask', route => route.fulfill({
    json: {
      question, answer: '十五米。', model: 'demo', used_chunk_count: 1,
      citations: [{ source_id: source, chunk_id: source + ':0', quote: '十五米' }],
    },
  }));
  await ui('nb-model-input').fill('demo');
  await page.keyboard.press('Escape');
  await ui('notebook-ask-submit-btn').click();
  await ui('notebook-ask-result').locator('[data-testid^="citation-chip-"]').first().click();
  await expect(ui('chunk-reader-content')).toContainText('十五米');
  await page.keyboard.press('Escape');
  await expect(ui('notebook-ask-result')).toContainText('十五米');
});

test('a failed output retries alone and a late response stays in its notebook', async ({ page }) => {
  const ui = (id: string) => page.getByTestId(id);
  await page.goto('/ui/notebooks');
  await ui('nb-options').click();
  await ui('nb-tenant-input').fill('e2e-retry-' + Date.now());
  await ui('new-notebook-title-input').fill('第一次实验');
  await ui('create-notebook-btn').click();
  await ui('source-title-input').fill('实验记录');
  await ui('source-text-input').fill('潮差可以达到十五米。');
  await ui('ingest-source-submit-btn').click();
  await expect(ui('sources-scope-summary')).toContainText('1/1');
  await page.route('**/notebooks/*/generate-batch', route => {
    const runs = route.request().postDataJSON().items.map(({ kind }: { kind: string }) =>
      ({ run_id: 'trial-' + kind, kind, status: 'queued' }));
    return route.fulfill({ json: { runs } });
  });
  await page.route('**/runs/trial-*/events', route => route.abort());
  await page.route('**/runs/trial-quiz', route => route.fulfill({
    json: { status: 'failed', error: 'api key missing: SECRET_SENTINEL' },
  }));
  await page.route('**/runs/trial-flashcards', route => route.fulfill({ json: { status: 'succeeded' } }));
  await ui('generator-batch-check-flashcards').click();
  await ui('generator-batch-check-quiz').click();
  await ui('edit-selected-workflow').click();
  await ui('run-workflow').click();
  const queue = ui('tracked-generator-runs');
  await expect(queue).toContainText('已完成');
  await expect(queue).toContainText('失败');
  await expect(queue).toContainText('密钥');
  await expect(page.locator('body')).not.toContainText('SECRET_SENTINEL');
  const pending = page.waitForEvent('request', r => r.url().endsWith('/generate'));
  let release!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  await page.route('**/notebooks/*/generate', async route => {
    await gate;
    await route.fulfill({ json: { kind: 'quiz', run_id: 'trial-quiz', status: 'queued' } });
  });
  await ui('retry-trial-quiz').click();
  const request = await pending;
  expect(request.postDataJSON().kind).toBe('quiz');
  await ui('nb-new').click();
  await ui('new-notebook-title-input').fill('第二次实验');
  await ui('create-notebook-btn').click();
  await expect(queue).toHaveCount(0);
  const finished = page.waitForEvent('requestfinished', r => r === request);
  release();
  await finished;
  await expect(ui('notebook-selector').locator('option:checked')).toHaveText('第二次实验');
  await expect(queue).toHaveCount(0);
  await expect(ui('notebook-error-banner')).toHaveCount(0);
  await expect(page.locator('[data-testid^="artifact-card-"]')).toHaveCount(0);
});
