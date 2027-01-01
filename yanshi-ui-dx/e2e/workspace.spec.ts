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
