import { test, expect } from '@playwright/test';
import { withDb, deleteKeyByDevice, countKeysByDevice } from '../../fixtures/db';

const DEVICE_ID = 'e2e-device-create-flow';

test.describe('create key modal', () => {
  test.afterEach(async () => {
    await withDb((c) => deleteKeyByDevice(c, DEVICE_ID));
  });

  test('create new key via modal persists and appears in table', async ({ page }) => {
    await page.goto('/keys');
    await page.getByRole('button', { name: /Create Key/i }).click();

    const modal = page.getByRole('heading', { name: 'Create New API Key' }).locator('..').locator('..');
    await expect(modal).toBeVisible();

    await modal.locator('input[type="text"]').first().fill(DEVICE_ID);
    await modal.locator('input[type="text"]').nth(1).fill('new-user');
    await modal.locator('input[type="email"]').fill('new-user@e2e.test');
    await modal.locator('select').selectOption({ label: 'Free' });

    await modal.getByRole('button', { name: /^Create Key$/ }).click();

    // Modal closes, row appears.
    await expect(page.getByRole('heading', { name: 'Create New API Key' })).toHaveCount(0);
    await expect(page.getByRole('cell', { name: DEVICE_ID })).toBeVisible();

    // DB assertion.
    const count = await withDb((c) => countKeysByDevice(c, DEVICE_ID));
    expect(count).toBe(1);
  });

  test('creation keeps the current filter and provides a copy action', async ({ page, context, browserName }) => {
    test.skip(browserName !== 'chromium', 'clipboard read needs chromium permissions');
    await context.grantPermissions(['clipboard-read', 'clipboard-write']);

    await page.goto('/keys?search=unrelated-device&create=true');
    const dialog = page.getByRole('dialog', { name: 'Create New API Key' });
    await expect(dialog).toBeVisible();
    await dialog.getByLabel(/Device ID/).fill(DEVICE_ID);
    await dialog.getByRole('button', { name: 'Create Key', exact: true }).click();

    const notice = page.getByRole('region', { name: 'New API key' });
    await expect(notice.getByRole('heading', { name: 'API key created' })).toBeVisible();
    await expect(dialog).toHaveCount(0);
    await expect(page).toHaveURL(/\/keys\?search=unrelated-device$/);
    await expect(page.getByRole('cell', { name: DEVICE_ID })).toHaveCount(0);

    const { rows: [created] } = await withDb((c) => c.query<{ key: string }>(
      'SELECT key FROM authentication_keys WHERE device_id = $1',
      [DEVICE_ID],
    ));
    await notice.getByRole('button', { name: 'Copy new API key' }).click();
    await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe(created.key);
    await expect(notice).not.toContainText(created.key);
  });
});
