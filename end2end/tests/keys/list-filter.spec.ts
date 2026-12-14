import { test, expect } from '@playwright/test';
import { withDb, insertKey, deleteKeyByKey, insertSubscriptionType, deleteSubscriptionTypeByName } from '../../fixtures/db';

const SEED_PREFIX = 'klab_e2e_list_';
const CUSTOM_PLAN = 'e2e_keys_list_custom';

test.describe('keys list + filter', () => {
  test.beforeAll(async () => {
    await withDb(async (c) => {
      await insertKey(c, {
        key: `${SEED_PREFIX}alpha`,
        device_id: 'list-device-alpha',
        subscription_type_name: 'free',
        username: 'alpha-user',
        email: 'alpha@e2e.test',
      });
      await insertKey(c, {
        key: `${SEED_PREFIX}beta`,
        device_id: 'list-device-beta',
        subscription_type_name: 'pro',
        username: 'beta-user',
        email: 'beta@e2e.test',
      });
      await insertKey(c, {
        key: `${SEED_PREFIX}expired`,
        device_id: 'list-device-expired',
        subscription_type_name: 'basic',
        expired_at: new Date(Date.now() - 3600 * 1000).toISOString(),
      });
      await insertSubscriptionType(c, { name: CUSTOM_PLAN, display_name: 'Custom key plan', is_active: false });
      await insertKey(c, {
        key: `${SEED_PREFIX}custom`,
        device_id: 'list-device-custom',
        subscription_type_name: CUSTOM_PLAN,
      });
    });
  });

  test.afterAll(async () => {
    await withDb(async (c) => {
      for (const suffix of ['alpha', 'beta', 'expired', 'custom']) {
        await deleteKeyByKey(c, `${SEED_PREFIX}${suffix}`);
      }
      await deleteSubscriptionTypeByName(c, CUSTOM_PLAN);
    });
  });

  test('table renders seeded rows', async ({ page }) => {
    await page.goto('/keys');
    await expect(page.getByRole('cell', { name: 'list-device-alpha' })).toBeVisible();
    await expect(page.getByRole('cell', { name: 'list-device-beta' })).toBeVisible();
  });

  test('search filter narrows to a single device (debounced 300ms)', async ({ page }) => {
    await page.goto('/keys');
    await page.getByRole('searchbox', { name: 'Search' }).fill('list-device-alpha');
    await expect(page.getByRole('cell', { name: 'list-device-alpha' })).toBeVisible();
    await expect(page.getByRole('cell', { name: 'list-device-beta' })).toHaveCount(0);
  });

  test('subscription dropdown filters by pro', async ({ page }) => {
    await page.goto('/keys');
    await page.locator('select').first().selectOption('pro');
    await expect(page.getByRole('cell', { name: 'list-device-beta' })).toBeVisible();
    await expect(page.getByRole('cell', { name: 'list-device-alpha' })).toHaveCount(0);
  });

  test('status filter shows only expired keys', async ({ page }) => {
    await page.goto('/keys');
    await page.locator('select').nth(1).selectOption('expired');
    await expect(page.getByRole('cell', { name: 'list-device-expired' })).toBeVisible();
    await expect(page.getByRole('cell', { name: 'list-device-alpha' })).toHaveCount(0);
  });

  test('custom inactive subscriptions remain filterable and clear resets the URL', async ({ page }) => {
    await page.goto('/keys?search=list-device&status=active&page=2');
    await page.getByLabel('Subscription', { exact: true }).selectOption({ label: 'Custom key plan' });
    await expect(page).toHaveURL(new RegExp(`subscription=${CUSTOM_PLAN}`));
    await expect(page.getByRole('cell', { name: 'list-device-custom' })).toBeVisible();
    await expect(page.getByRole('cell', { name: 'list-device-alpha' })).toHaveCount(0);

    await page.getByRole('button', { name: 'Clear filters' }).click();
    await expect(page).toHaveURL(/\/keys$/);
    await expect(page.getByRole('cell', { name: 'list-device-alpha' })).toBeVisible();
  });
});
