import { test, expect } from '@playwright/test';

test.describe('dashboard stats', () => {
  test('renders four stats cards with numeric values', async ({ page }) => {
    await page.goto('/dashboard');
    await expect(page.getByRole('heading', { name: 'Dashboard' })).toBeVisible();

    for (const title of ['Total Keys', 'Active Keys', 'Expired Keys', 'Revoked Keys']) {
      const card = page.getByText(title).locator('..');
      await expect(card).toBeVisible();
      const value = await card.locator('p.text-2xl').innerText();
      expect(value).toMatch(/^\d+$/);
    }
  });

  test('baseline seed reflects in Total Keys (≥ 3 seeded rows)', async ({ page }) => {
    await page.goto('/dashboard');
    const totalCard = page.getByText('Total Keys').locator('..');
    const value = Number(await totalCard.locator('p.text-2xl').innerText());
    expect(value).toBeGreaterThanOrEqual(3);
  });

  test('date range picker keeps filtered statistics separate from live insights', async ({ page }) => {
    await page.goto('/dashboard');
    await page.waitForLoadState('networkidle');
    const activeLink = page.getByRole('link', { name: /Active Keys/ });
    await expect(activeLink).toHaveAttribute('href', '/keys?status=active');

    await page.getByLabel('Creation date', { exact: true }).selectOption('7d');
    await expect(page.getByText('Active Keys', { exact: true })).toBeVisible();
    await expect(activeLink).toHaveCount(0);
    await expect(page.getByRole('heading', { name: 'Expiring Soon' })).toBeVisible();
  });
});

test('dashboard creation shortcut opens a keyboard-ready drawer', async ({ page }) => {
  await page.goto('/dashboard');
  await page.getByRole('link', { name: 'Create Key' }).click();
  const drawer = page.getByRole('dialog', { name: 'Create New API Key' });
  await expect(drawer.getByRole('button', { name: 'Close dialog' })).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(drawer).toHaveCount(0);
  await expect(page).toHaveURL(/\/keys$/);
});
