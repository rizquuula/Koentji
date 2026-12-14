import { test, expect } from '@playwright/test';
import { STORAGE_STATE_PATH } from '../../fixtures/env';

test.describe('workspace navigation', () => {
  test.use({ storageState: STORAGE_STATE_PATH });

  test('the mobile menu is keyboard accessible and restores focus', async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto('/dashboard');
    const open = page.getByRole('button', { name: 'Open menu' });
    await open.click();
    await expect(page.getByRole('button', { name: 'Close menu' })).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(open).toBeFocused();
    await open.click();
    await page.getByRole('link', { name: 'Keys', exact: true }).click();
    await expect(page.getByRole('heading', { name: 'API Keys' })).toBeVisible();
  });

  test('the admin pages fit a phone viewport', async ({ page }) => {
    await page.setViewportSize({ width: 375, height: 790 });
    for (const path of ['/dashboard', '/keys', '/analytics', '/subscriptions', '/limits-interval']) {
      await page.goto(path);
      await page.waitForLoadState('networkidle');
      await expect(page.locator('main h1')).toBeVisible();
      expect(await page.evaluate(() => document.documentElement.scrollWidth), path).toBeLessThanOrEqual(375);
    }
  });

  test('display choices survive navigation', async ({ page }) => {
    await page.emulateMedia({ colorScheme: 'light' });
    await page.goto('/dashboard');
    await page.getByRole('button', { name: 'Use dark theme' }).click();
    await page.getByRole('button', { name: 'Toggle sidebar' }).click();
    await page.getByRole('link', { name: 'Keys', exact: true }).click();
    await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
    await expect(page.locator('html')).toHaveAttribute('data-rail', 'compact');
    await page.getByRole('button', { name: 'Use light theme' }).click();
    await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');
  });
});
