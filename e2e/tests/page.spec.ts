import type { Page } from '@playwright/test';
import { expect, test } from './mixer';

const state = (page: Page) => page.getByRole('status');
const wrong = (page: Page) => page.getByRole('region', { name: 'Čo nie je v poriadku' }).getByRole('listitem');

test('it says whether the mixer plays, as it is switched @phone', async ({ page, mixer }) => {
  await page.goto('/');
  await expect(state(page)).toContainText('Mixer je vypnutý');
  await expect(state(page)).toContainText('cez tento mixer nejde');
  const { version } = await mixer.status();
  await expect(page.getByLabel('Verzia')).toHaveText(`v${version}`);

  await mixer.post('on');
  await expect(state(page)).toContainText('Mixer hrá');
  await expect(state(page)).toContainText('ide cez tento mixer');
  const numbers = page.getByRole('region', { name: 'Zvuková karta' });
  // Three counts, and how long it took to compute the longest block, which is never nothing.
  await expect(numbers.getByRole('definition')).toHaveText([/^\d+$/, /^\d+$/, /^\d+$/, /^[1-9]\d*$/]);

  await mixer.post('off');
  await expect(state(page)).toContainText('Mixer je vypnutý');
  await expect(numbers).toHaveCount(0);
  // Nothing is beside the screen of a phone.
  const wide = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(wide).toBeLessThanOrEqual(0);
});

test('it says what is not as it should be', async ({ page, mixer }) => {
  await mixer.post('on');
  await page.goto('/');
  await expect(state(page)).toContainText('Mixer hrá');
  // The plug-in is not there, and the strip is heard without it.
  await expect(wrong(page)).toHaveText([/^Pluginy alebo dfb stopy voice teraz nepočuť/]);
  mixer.killSound();
  await expect(wrong(page).filter({ hasText: 'spadol a sám sa znova spustil, počet: 1.' })).toHaveCount(1);
  await expect(state(page)).toContainText('Mixer hrá');
});

test('it says with what the mixer began, in the time of the hall', async ({ page, mixer }) => {
  const { settings } = await mixer.status();
  expect(settings.written).toBe('2027-01-02T18:05:00Z');
  await page.goto('/');
  const begun = page.getByRole('region', { name: 'Nastavenia, s ktorými začal' }).getByRole('definition');
  await expect(begun).toHaveText(['settings.json', /^2\. 1\. 2027,? 19:05/]);
});

test('a page that is left open says when the mixer is gone, and comes back', async ({ page, mixer, allowed }) => {
  allowed.push(/WebSocket connection to .* failed/, /net::ERR_CONNECTION_REFUSED/);
  await mixer.post('on');
  await page.goto('/');
  await expect(state(page)).toContainText('Mixer hrá');
  await mixer.stop();
  await expect(state(page)).toContainText('Mixer neodpovedá');
  // What was true before is not shown any more.
  await expect(page.getByText('Mixer hrá')).toHaveCount(0);
  await mixer.start();
  await expect(state(page)).toContainText('Mixer hrá');
});
