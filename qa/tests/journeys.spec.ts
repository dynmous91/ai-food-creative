import { spawn, type ChildProcess } from 'node:child_process';
import { expect, test, type Page } from '@playwright/test';
import { root, scenario } from './native';
import AxeBuilder from '@axe-core/playwright';

let stack: ChildProcess | undefined;
let logs = '';
test.beforeAll(async () => {
  stack = spawn('bash', ['qa/with-db.sh','serve'], { cwd: root });
  const running = stack;
  await new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => { running.kill('SIGTERM'); reject(new Error('QA stack startup timed out: ' + logs.slice(-4000))); }, 240_000);
    const append = (data: Buffer) => {
      logs += data.toString();
      if (logs.includes('QA_STACK_READY')) { clearTimeout(timer); resolve(); }
    };
    running.stdout!.on('data', append);
    running.stderr!.on('data', append);
    running.on('error', err => { clearTimeout(timer); reject(err); });
    running.on('exit', code => { clearTimeout(timer); reject(new Error('QA stack exited: ' + code + '\n' + logs.slice(-6000))); });
  });
});
test.afterAll(async () => {
  if (stack && stack.exitCode === null && stack.signalCode === null) {
    const running = stack;
    await new Promise<void>(resolve => {
      const timer = setTimeout(resolve, 30_000);
      running.once('close', () => { clearTimeout(timer); resolve(); });
      running.kill('SIGTERM');
    });
  }
});
test.afterEach(async ({}, info) => {
  await info.attach('stack.log', { body: logs.slice(-120_000), contentType: 'text/plain' });
});

async function start(page: Page, user: string) {
  // Stack is ephemeral and user IDs are deliberately distinct per scenario.
  await page.addInitScript(id => localStorage.setItem('pengguna', id), user);
  // Exercise the product's plain-text sharing fallback on every Chromium profile.
  await page.addInitScript(() => Object.defineProperty(navigator, 'share', { value: undefined, configurable: true }));
  await page.goto('/');
  await expect(page.locator('#make')).toBeVisible();
  if (await page.locator('#user').inputValue() !== user) {
    await page.locator('#user').selectOption(user);
    await expect(page.locator('#make')).toBeVisible();
    await expect(page.locator('#user')).toHaveValue(user);
  }
}

test('E-01 | choose, save, shop, mark owned and reopen on desktop', scenario('E-01','BR-01, BR-02 / F2, F3, F8–F14','Three meals, four servings, item provenance and persisted owned status'), async ({ page }) => {
  await start(page, '1');
  await test.step('Choose a one-day plan and verify the real API result matches the screen', async () => {
    await page.getByRole('radio', { name: '1 hari', exact: true }).check();
    const result = page.waitForResponse(r => r.url().endsWith('/v1/plans') && r.request().method() === 'POST');
    await page.locator('#make').click();
    const response = await result;
    expect(response.ok()).toBeTruthy();
    const plan = await response.json();
    expect(plan.filled).toBe(3);
    expect(new Set(plan.days.flatMap((d: any) => d.recipes.map((r: any) => r.id))).size).toBe(3);
    await expect(page.locator('#result')).toContainText('3 masakan untuk 1 hari');
  });
  await test.step('Persist meals and create the grocery list from the plan', async () => {
    await page.locator('#servings').fill('4');
    const created = page.waitForResponse(r => r.url().endsWith('/v1/grocery-lists') && r.request().method() === 'POST');
    await page.locator('#save-list').click();
    const res = await created;
    expect(res.ok()).toBeTruthy();
    const list = await res.json();
    await expect(page.locator('#list-title')).toBeVisible();
    const response = await page.request.get('/v1/grocery-lists/' + list.id, {headers: {'x-demo-user':'1'}});
    expect(response.ok()).toBeTruthy();
    const persisted = await response.json();
    expect(persisted.recipes).toHaveLength(3);
    expect(persisted.recipes.every((r: any) => r.servings === 4)).toBeTruthy();
    expect(persisted.items.length).toBeGreaterThan(0);
    expect(persisted.items.every((i: any) => i.sources.length > 0)).toBeTruthy();
    const otherUser = await page.request.get('/v1/grocery-lists/' + list.id, {headers: {'x-demo-user':'20'}});
    expect(otherUser.status()).toBe(404);
  });
  await test.step('Mark an ingredient owned, reopen the list and verify durable status', async () => {
    const tick = page.locator('.items input[type=checkbox]').first();
    const id = await tick.getAttribute('id');
    expect(id).toBeTruthy();
    const changed = page.waitForResponse(r => r.request().method() === 'PATCH' && r.url().includes('/items/'));
    await tick.check();
    expect((await changed).ok()).toBeTruthy();
    await page.locator('#all-lists').click();
    const list = page.locator('#belanja-view button[id^=list-]').first();
    await expect(list).toBeVisible();
    await list.click();
    await expect(page.locator('#' + id)).toBeChecked();
    await page.locator('#share').click();
    await expect(page.getByRole('textbox', { name: 'Teks daftar' })).toBeVisible();
  });
});

test('E-02 | shortage preserves requested criteria and explains empty slots', scenario('E-02','BR-01 / F4–F5','Rare ingredient/time combination cannot silently relax criteria or fill nonexistent meals'), async ({page}) => {
  await start(page, '2');
  await page.getByRole('radio', { name: '7 hari', exact: true }).check();
  await page.locator('#ingredient').fill('bebek');
  await page.locator('#add-ingredient').click();
  await page.locator('#more').click();
  await page.getByRole('radio', { name: 'sampai 15 menit', exact: true }).check();
  const result = page.waitForResponse(r => r.url().endsWith('/v1/plans') && r.request().method() === 'POST');
  await page.locator('#make').click();
  const response = await result;
  expect(response.ok()).toBeTruthy();
  const plan = await response.json();
  expect(plan.requested).toBe(21);
  expect(plan.filled).toBeLessThan(21);
  expect(plan.criteria.ingredients).toContain('bebek');
  expect(plan.criteria.maxMinutes).toBe(15);
  await expect(page.locator('#result')).toContainText(/Dibutuhkan 21, terisi \d+/);
  await expect(page.getByText('Supaya pilihannya lebih banyak')).toBeVisible();
});

test('E-03 | mobile chat clarifies a specific meal and supports undo', scenario('E-03','BR-01 / F18–F20','A typed request generates nine meals; ambiguous swap leaves the plan unchanged; confirmed change affects only one slot; undo restores plan'), async ({page}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await start(page, '3');
  const say = async (message: string) => {
    await page.getByRole('textbox', {name:'Pesan Anda'}).fill(message);
    const response = page.waitForResponse(r => r.url().endsWith('/messages') && r.request().method() === 'POST');
    await page.getByRole('textbox', {name:'Pesan Anda'}).press('Enter');
    const result = await response;
    expect(result.ok()).toBeTruthy();
    // Wait for the UI to finish handling the message before sending the next one.
    await expect(page.getByRole('textbox', {name:'Pesan Anda'})).toHaveValue('');
    return result.json();
  };
  const ids = (plan: any) => plan.days.flatMap((d: any) => d.recipes.map((r: any) => r.id));
  const original = await say('3 hari, masakan cepat dengan ayam');
  expect(original.plan.filled).toBe(9);
  await expect(page.locator('#result')).toContainText('9 masakan untuk 3 hari');
  const asked = await say('ganti hari ke-2 jadi ikan');
  expect(asked.changed).toBe(false);
  await expect(page.locator('#chat')).toContainText('Masakan mana di hari ke-2?');
  const swapped = await say('yang pertama');
  expect(swapped.changed).toBe(true);
  const before = ids(original.plan);
  const after = ids(swapped.plan);
  expect(after.filter((id: number, i: number) => id !== before[i])).toHaveLength(1);
  expect(after[3]).not.toBe(before[3]);
  const undo = page.waitForResponse(r => r.url().endsWith('/changes') && r.request().method() === 'POST');
  await page.locator('#undo').click();
  expect((await undo).ok()).toBeTruthy();
  await expect(page.locator('#result')).toContainText('9 masakan untuk 3 hari');
  const saved = await page.request.get('/v1/plans/' + original.plan.id, {headers:{'x-demo-user':'3'}});
  expect(ids(await saved.json())).toEqual(before);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});

test('E-04 | keyboard navigation and automated accessibility', scenario('E-04','BR-01, BR-02 / A-06','Keyboard reaches skip link and main content; no serious or critical automated WCAG violations on planning view'),async ({page},info)=>{
  await start(page,'4');
  await page.keyboard.press('Tab');
  await expect(page.getByRole('link',{name:'Langsung ke isi'})).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.locator('#isi')).toBeFocused();
  const result=await new AxeBuilder({page}).withTags(['wcag2a','wcag2aa','wcag21a','wcag21aa']).analyze();
  await info.attach('axe-results.json',{body:JSON.stringify(result,null,2),contentType:'application/json'});
  expect(result.violations.filter(v=>v.impact==='serious'||v.impact==='critical')).toEqual([]);
});

test('E-05 | private catalog status is visible and reconciled', scenario('E-05','BR-03 / AC-25 / A-05','Private status shows active catalog and balanced latest import; public API does not expose operational status'),async ({page})=>{
  const denied=await page.request.get('/review/v1/status');
  expect(denied.status()).toBe(404);
  const status=await page.request.get('http://127.0.0.1:18091/review/v1/status');
  expect(status.ok()).toBeTruthy();
  const data=await status.json();
  expect(data.catalog.version).toBeGreaterThan(0);
  expect(data.catalog.ready).toBeGreaterThan(0);
  expect(data.runs.length).toBeGreaterThan(0);
  const latest=data.runs[0];
  expect(latest.rows_read-latest.rows_loaded-latest.set_aside-latest.left_out).toBe(0);
  await page.goto('http://127.0.0.1:18091/');
  await expect(page.locator('#status')).toContainText('Katalog versi '+data.catalog.version);
  await expect(page.locator('#status')).toContainText(/umur versi \d+ jam/);
  await expect(page.locator('#status')).toContainText('Pembaruan terakhir');
});

// ---------------------------------------------------------------- calendar, shopping and recovery

const at = (days: number) => {
  const date = new Date();
  date.setDate(date.getDate() + days);
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`;
};

/** What the service holds, read past the page, so a screen cannot vouch for itself. */
async function stored(page: Page, user: string, path: string) {
  const response = await page.request.get(path, { headers: { 'x-demo-user': user } });
  expect(response.ok(), path).toBeTruthy();
  return response.json();
}
const meals = async (page: Page, user: string) => (await stored(page, user, `/v1/meals?from=${at(0)}&to=${at(31)}`)).meals;

async function plan(page: Page, user: string, recipeId: number, date: string, servings = 4) {
  const response = await page.request.post('/v1/meals', { headers: { 'x-demo-user': user }, data: { recipeId, date, servings } });
  expect(response.ok(), await response.text()).toBeTruthy();
  return (await response.json()).mealIds[0] as string;
}
const visit = (page: Page, name: 'buat' | 'kalender' | 'belanja') => page.locator(`nav a[href="#${name}"]`).click();

async function accessible(page: Page, info: import('@playwright/test').TestInfo, name: string) {
  const result = await new AxeBuilder({ page }).withTags(['wcag2a','wcag2aa','wcag21a','wcag21aa']).analyze();
  await info.attach(`axe-${name}.json`, { body: JSON.stringify(result.violations, null, 2), contentType: 'application/json' });
  expect.soft(result.violations.filter(v => v.impact === 'serious' || v.impact === 'critical').map(v => `${name}: ${v.id}`)).toEqual([]);
  expect.soft(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth), `${name}: sideways overflow`).toBeLessThanOrEqual(0);
}

test('E-06 | calendar: add, change, refuse a full date and delete', scenario('E-06','BR-01 / F3, F6, F7, AC 3–5','Every calendar change is stored; a sixth recipe on a date is refused with the reason and the earlier value comes back'), async ({ page }) => {
  await start(page, '5');
  for (const recipe of [900003, 900004, 900005, 900006, 900007]) await plan(page, '5', recipe, at(2));
  await visit(page, 'kalender');
  await test.step('Add one official recipe by name', async () => {
    await page.locator('#add-date').fill(at(1));
    await page.locator('#add-meal').click();
    const dialog = page.getByRole('dialog');
    await dialog.getByRole('searchbox', { name: 'Cari nama resep' }).fill('Kukus Daging Sapi Rica');
    await dialog.getByRole('button', { name: 'Pilih Kukus Daging Sapi Rica', exact: true }).first().click();
    await expect(dialog).toBeHidden();
    await expect(page.locator('#notice')).toContainText('ditambahkan');
  });
  const meal = (await meals(page, '5')).find((m: any) => m.date === at(1));
  expect(meal.name).toBe('Kukus Daging Sapi Rica');
  await test.step('Change the servings', async () => {
    await page.locator(`#servings-${meal.id}`).fill('6');
    await page.locator(`#servings-${meal.id}`).press('Tab');
    await expect(page.locator('#notice')).toHaveText('Porsi diubah.');
    expect((await meals(page, '5')).find((m: any) => m.id === meal.id).servings).toBe(6);
  });
  await test.step('A full date refuses it, says why, and the page shows the date that is still stored', async () => {
    await page.locator(`#date-${meal.id}`).fill(at(2));
    await expect(page.locator('#notice')).toContainText('sudah berisi 5 resep');
    await expect(page.locator(`#date-${meal.id}`)).toHaveValue(at(1));
    expect((await meals(page, '5')).filter((m: any) => m.date === at(2))).toHaveLength(5);
  });
  await test.step('A free date accepts it, also after the page is opened again', async () => {
    await page.locator(`#date-${meal.id}`).fill(at(3));
    await expect(page.locator('#notice')).toContainText('dipindahkan');
    await page.reload();
    await expect(page.locator(`#date-${meal.id}`)).toHaveValue(at(3));
  });
  await test.step('The month view shows it, and deleting removes it', async () => {
    await page.locator('#view-month').click();
    if (at(3).slice(0, 7) !== at(0).slice(0, 7)) await page.locator('#month-after').click();
    await expect(page.getByRole('table').getByRole('button', { name: meal.name, exact: true }).first()).toBeVisible();
    await page.locator('#view-list').click();
    await page.locator(`#remove-${meal.id}`).click();
    await expect(page.locator('#notice')).toContainText('dihapus dari kalender');
    expect((await meals(page, '5')).map((m: any) => m.id)).not.toContain(meal.id);
  });
});

test('E-07 | shopping: list from dates, changed plan, notes, report, rename and delete', scenario('E-07','BR-02 / F8–F15','The list waits for the user to update it; notes survive the update; a bigger amount is needed again; every action is stored'), async ({ page }) => {
  await start(page, '6');
  const meal = await plan(page, '6', 900001, at(1));
  await plan(page, '6', 900004, at(2));
  await visit(page, 'kalender');
  await page.locator('#make-list').click();
  await expect(page.locator('#notice')).toHaveText('Pilih minimal satu tanggal.');
  for (const box of await page.locator('fieldset .chip input[type=checkbox]:visible').all()) await box.check();
  await page.locator('#list-name').fill('Belanja QA');
  const made = page.waitForResponse(r => r.url().endsWith('/v1/grocery-lists') && r.request().method() === 'POST');
  await page.locator('#make-list').click();
  const { id, items } = await (await made).json();
  const list = () => stored(page, '6', `/v1/grocery-lists/${id}`);
  await expect(page.locator('#list-title')).toHaveText('Belanja QA');
  const meat = items.find((item: any) => item.sources.some((s: any) => s.original.includes('350 g daging sapi')));
  const row = page.locator('li', { has: page.locator(`#item-${meat.id}`) }).last();
  await test.step('Note, report and tick the meat', async () => {
    await page.locator(`#why-${meat.id}`).click();
    await expect(row).toContainText('350 g daging sapi, iris tipis');
    await page.locator(`#note-${meat.id}`).click();
    await page.getByRole('dialog').getByRole('textbox', { name: 'Catatan' }).fill('<b>has dalam</b>');
    await page.getByRole('dialog').getByRole('button', { name: 'Simpan' }).click();
    await expect(row).toContainText('catatan: <b>has dalam</b>');
    await page.locator(`#report-${meat.id}`).click();
    await expect(row).toContainText('masalah sudah dilaporkan');
    await page.locator(`#item-${meat.id}`).check();
    await expect.poll(async () => (await list()).items.find((i: any) => i.key === meat.key).status).toBe('owned');
  });
  await test.step('Twice the servings in the plan change nothing until the user agrees', async () => {
    expect((await page.request.patch(`/v1/meals/${meal}`, { headers: { 'x-demo-user': '6' }, data: { servings: 8 } })).ok()).toBeTruthy();
    await page.reload();
    await page.getByRole('button', { name: 'Belanja QA' }).click();
    await expect(page.getByText('Rencana masakan berubah sejak daftar ini dibuat.')).toBeVisible();
    await expect(row).toContainText('350 g');
    await page.locator('#refresh').click();
    await expect(row).toContainText('700 g');
    await expect(row).toContainText('butuh lebih banyak dari sebelumnya');
    await expect(row).toContainText('catatan: <b>has dalam</b>');
    await expect(page.locator(`#item-${meat.id}`)).not.toBeChecked();
    await expect(page.locator('#refresh')).toBeHidden();
  });
  await test.step('Show one recipe, rename and delete', async () => {
    const all = await page.locator('.items > li').count();
    await page.locator('#only-recipe').selectOption('900004');
    const some = await page.locator('.items > li').count();
    const expected = (await list()).items.filter((i: any) => i.sources.some((s: any) => s.recipeId === 900004)).length;
    expect([some, some < all]).toEqual([expected, true]);
    await page.locator('#rename').click();
    await page.getByRole('dialog').getByRole('textbox', { name: 'Nama' }).fill('Pasar Minggu');
    await page.getByRole('dialog').getByRole('button', { name: 'Simpan' }).click();
    await expect(page.locator('#list-title')).toHaveText('Pasar Minggu');
    await page.locator('#delete').click();
    await page.getByRole('dialog').getByRole('button', { name: 'Hapus', exact: true }).click();
    await expect(page.locator('#notice')).toHaveText('Daftar dihapus.');
    expect((await stored(page, '6', '/v1/grocery-lists')).lists).toEqual([]);
    expect(await meals(page, '6')).toHaveLength(2);
  });
});

test('E-08 | in the shop without a connection', scenario('E-08','BR-02 / F13, F14, A-06','An opened list stays readable and says it is a copy; a tick that could not be saved is taken back; everything works again afterwards'), async ({ page, context }) => {
  await start(page, '7');
  await plan(page, '7', 900001, at(1));
  const created = await page.request.post('/v1/grocery-lists', { headers: { 'x-demo-user': '7' }, data: { name: 'Di toko', dates: [at(1)] } });
  const { id, items } = await created.json();
  await visit(page, 'belanja');
  await page.locator(`#list-${id}`).click();
  await expect(page.locator('.items > li')).toHaveCount(items.length);
  const tick = page.locator(`#item-${items[0].id}`);

  await context.setOffline(true);
  await tick.click();
  await expect(page.locator('#notice')).toContainText('Tidak bisa terhubung ke layanan');
  await expect(tick).not.toBeChecked();
  await visit(page, 'buat');
  await visit(page, 'belanja');
  await expect(page.getByText('Tidak tersambung. Ini salinan terakhir, belum diperbarui.')).toBeVisible();
  await expect(page.locator('.items > li')).toHaveCount(items.length);

  await context.setOffline(false);
  await visit(page, 'buat');
  await visit(page, 'belanja');
  await expect(page.getByText('Tidak tersambung.')).toBeHidden();
  await tick.check();
  await expect.poll(async () => (await stored(page, '7', `/v1/grocery-lists/${id}`)).items[0].status).toBe('owned');
});

test('E-09 | a shortage is solved only by the change the user picks', scenario('E-09','BR-01 / F4, F5, AC 2, AC 16','An offer shows its effect, changes only what it names, completes the plan, and each criterion can be removed'), async ({ page }) => {
  await start(page, '8');
  await page.getByRole('radio', { name: '7 hari', exact: true }).check();
  await page.locator('#ingredient').fill('bebek');
  await page.locator('#add-ingredient').click();
  await page.locator('#more').click();
  await page.getByRole('radio', { name: 'sampai 15 menit', exact: true }).check();
  const made = async (press: () => Promise<void>) => {
    const answer = page.waitForResponse(r => r.url().endsWith('/v1/plans') && r.request().method() === 'POST');
    await press();
    return (await answer).json();
  };
  const short = await made(() => page.locator('#make').click());
  const offer = short.alternatives.find((o: any) => 'maxMinutes' in o.change && o.change.maxMinutes);
  expect(offer, JSON.stringify(short.alternatives)).toBeTruthy();
  const choice = page.getByRole('listitem').filter({ has: page.getByRole('button', { name: `Waktu sampai ${offer.change.maxMinutes} menit`, exact: true }) });
  await expect(choice).toContainText(`+${offer.adds} resep`);
  const longer = await made(() => choice.getByRole('button').click());
  expect(longer.criteria).toEqual({ ...short.criteria, maxMinutes: offer.change.maxMinutes });
  expect(longer.matches).toBe(short.matches + offer.adds);
  const free = await made(() => page.getByRole('button', { name: 'Hapus kriteria bebek' }).click());
  expect(free.criteria).toEqual({ ...longer.criteria, ingredients: [] });
  expect(free.filled).toBe(21);
  await expect(page.locator('#result')).toContainText('21 masakan untuk 7 hari.');
  await expect(page.getByText('Supaya pilihannya lebih banyak')).toBeHidden();
});

test('E-10 | chat saves nothing without a confirmation', scenario('E-10','BR-01, BR-02 / F18, F20, AC 19','A typed request to save asks first; No keeps the calendar empty; Yes saves the plan and makes the list'), async ({ page }) => {
  await start(page, '9');
  const say = async (text: string) => {
    const field = page.getByRole('textbox', { name: 'Pesan Anda' });
    await field.fill(text);
    await field.press('Enter');
    await expect(field).toHaveValue('');
  };
  await say('1 hari dengan ikan');
  await expect(page.locator('#result')).toContainText('3 masakan untuk 1 hari');
  await say('tolong simpan');
  await expect(page.locator('#chat')).toContainText('Simpan rencana ini ke kalender?');
  expect(await meals(page, '9')).toEqual([]);
  await page.locator('#chat').getByRole('button', { name: 'Tidak' }).click();
  await expect(page.locator('#chat').getByRole('button', { name: 'Ya, simpan' })).toBeHidden();
  expect(await meals(page, '9')).toEqual([]);
  await say('buat daftar belanja');
  await expect(page.locator('#chat')).toContainText('Simpan rencana ini dan buat daftar belanjanya?');
  expect((await stored(page, '9', '/v1/grocery-lists')).lists).toEqual([]);
  await page.locator('#chat').getByRole('button', { name: 'Ya, simpan' }).click();
  await expect(page.locator('#list-title')).toBeVisible();
  expect(await meals(page, '9')).toHaveLength(3);
  expect((await stored(page, '9', '/v1/grocery-lists')).lists).toHaveLength(1);
});

test('E-11 | calendar, shopping and review pages on a phone are accessible', scenario('E-11','BR-01, BR-02, BR-03 / A-06','No serious or critical automated WCAG violation and no sideways scrolling at 390 px'), async ({ page }, info) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await start(page, '10');
  for (const recipe of [900001, 900003]) await plan(page, '10', recipe, at(1));
  await page.request.post('/v1/grocery-lists', { headers: { 'x-demo-user': '10' }, data: { name: 'Daftar', dates: [at(1)] } });
  await page.getByRole('radio', { name: '1 hari', exact: true }).check();
  await page.locator('#make').click();
  await expect(page.locator('#result')).toContainText('masakan untuk 1 hari');
  // A conversation long enough to scroll.
  for (const text of ['halo', 'kenapa masakan pertama?', 'cuaca besok?', 'halo lagi', 'ganti hari 1', 'cuaca lusa?']) {
    await page.getByRole('textbox', { name: 'Pesan Anda' }).fill(text);
    await page.getByRole('textbox', { name: 'Pesan Anda' }).press('Enter');
    await expect(page.getByRole('textbox', { name: 'Pesan Anda' })).toHaveValue('');
  }
  expect(await page.locator('#chat').evaluate(chat => chat.scrollHeight > chat.clientHeight)).toBe(true);
  await accessible(page, info, 'plan');
  await visit(page, 'kalender');
  await expect(page.locator('#make-list')).toBeVisible();
  await accessible(page, info, 'calendar-list');
  await page.locator('#view-month').click();
  await expect(page.getByRole('table')).toBeVisible();
  await accessible(page, info, 'calendar-month');
  await visit(page, 'belanja');
  await page.locator('#belanja-view button[id^=list-]').first().click();
  await expect(page.locator('#list-title')).toBeVisible();
  await accessible(page, info, 'shopping');
  await page.goto('http://127.0.0.1:18091/');
  await expect(page.locator('#status')).toContainText('Katalog versi');
  await accessible(page, info, 'review');
});

// Keep this last: it stops the AI service of this stack, which the other journeys need.
test('E-12 | planning, shopping and saving go on while the AI is down', scenario('E-12','BR-01, BR-03 / F17, AC 12','After the AI service stops, plans are complete, say they used the basic method, buttons work, chat explains itself, and the operator sees the failures'), async ({ page }) => {
  const failures = async () => {
    const status = await (await page.request.get('http://127.0.0.1:18091/review/v1/status')).json();
    return status.ai.reduce((sum: number, row: any) => sum + row.failed, 0);
  };
  await start(page, '11');
  const before = await failures();
  const ai = Number(logs.match(/QA_PIDS: \d+ (\d+) \d+/)?.[1]);
  expect(ai).toBeGreaterThan(1);
  process.kill(ai);
  await expect.poll(() => fetch('http://127.0.0.1:18092/health').then(() => 'up', () => 'down')).toBe('down');

  await page.getByRole('radio', { name: '3 hari', exact: true }).check();
  await page.locator('#make').click();
  await expect(page.locator('#result')).toContainText('9 masakan untuk 3 hari. Dibuat dengan cara dasar, tanpa AI.');
  const first = page.locator('#meal-0-0-open');
  const name = await first.textContent();
  await page.locator('#meal-0-0-swap').click();
  await expect(first).not.toHaveText(name!);
  await page.getByRole('textbox', { name: 'Pesan Anda' }).fill('ganti hari ke-2 jadi ikan');
  await page.getByRole('textbox', { name: 'Pesan Anda' }).press('Enter');
  await expect(page.locator('#chat')).toContainText('AI lokal sedang tidak tersedia. Tombol tetap berfungsi');
  await page.locator('#save-list').click();
  await expect(page.locator('#list-title')).toBeVisible();
  expect(await meals(page, '11')).toHaveLength(9);
  expect(await failures()).toBeGreaterThan(before);
});
