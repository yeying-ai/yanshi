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
