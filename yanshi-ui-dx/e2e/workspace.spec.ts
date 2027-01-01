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
