// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';

import { ApiError, api } from './api';
import { apply, describe as inWords, labels, noCriteria } from './criteria';
import { busy, h, show } from './dom';
import { addDays, ageHours, rowBalance, weeksOf } from './format';
import { stepTexts } from './recipe';

afterEach(() => vi.unstubAllGlobals());

describe('criteria', () => {
  it('shows every criterion as a label that removes only itself', () => {
    const criteria = { ...noCriteria(), ingredients: ['ayam', 'ikan'], nutrition: 'low-fat', maxMinutes: 25, notSpicy: true, wish: 'hangat' };
    const found = labels(criteria);
    expect(found.map((label) => label.text)).toEqual(['ayam', 'ikan', 'rendah lemak', 'paling lama 25 menit', 'tanpa cabai', '“hangat”']);
    expect(found[0]?.without).toEqual({ ...criteria, ingredients: ['ikan'] });
    expect(found[3]?.without).toEqual({ ...criteria, maxMinutes: null });
    expect(labels(noCriteria())).toEqual([]);
  });

  it('applies an offered change', () => {
    const criteria = { ...noCriteria(), ingredients: ['bebek'], maxMinutes: 15 };
    expect(apply(criteria, 7, { maxMinutes: null })).toEqual({ days: 7, criteria: { ...criteria, maxMinutes: null } });
    expect(apply(criteria, 7, { addIngredient: 'ayam' }).criteria.ingredients).toEqual(['bebek', 'ayam']);
    expect(apply(criteria, 7, { days: 3 })).toEqual({ days: 3, criteria });
    expect([inWords({ maxMinutes: null }), inWords({ maxMinutes: 45 }), inWords({ allowRepeats: true })]).toEqual([
      'Tanpa batas waktu', 'Waktu sampai 45 menit', 'Resep boleh berulang di hari lain',
    ]);
  });
});

describe('criteria the analysis lists in F2 and F5', () => {
  const full = {
    ...noCriteria(), ingredients: ['ayam'], categories: ['sup'], products: ['Kaldu Contoh'], nutrition: 'high-protein',
    minMinutes: 60, notSpicy: true, allowRepeats: true, wish: 'segar',
  };

  it('can remove every kind of criterion until none is left', () => {
    let criteria = full;
    const removed: string[] = [];
    for (let label = labels(criteria)[0]; label; label = labels(criteria)[0]) {
      removed.push(label.text);
      criteria = label.without as typeof full;
    }
    expect(removed).toEqual(['ayam', 'sup', 'Kaldu Contoh', 'tinggi protein', 'paling sedikit 60 menit', 'tanpa cabai', 'resep boleh berulang', '“segar”']);
    expect(criteria).toEqual(noCriteria());
  });

  it.each([
    [{ minMinutes: null }, 'Tanpa syarat masak lama', { minMinutes: null }],
    [{ nutrition: null }, 'Tanpa syarat gizi', { nutrition: null }],
    [{ products: [] }, 'Tanpa syarat produk', { products: [] }],
    [{ notSpicy: false }, 'Boleh memakai cabai', { notSpicy: false }],
    [{ addCategory: 'salad' }, 'Tambah kategori salad', { categories: ['sup', 'salad'] }],
    [{ addIngredient: 'ikan' }, 'Tambah bahan ikan', { ingredients: ['ayam', 'ikan'] }],
  ])('names the offer %j and changes only that', (change, words, changed) => {
    expect(inWords(change)).toBe(words);
    expect(apply(full, 7, change)).toEqual({ days: 7, criteria: { ...full, ...changed } });
  });
});

describe('dates', () => {
  it('counts days over months and years', () => {
    expect(addDays('2026-12-31', 1)).toBe('2027-01-01');
    expect(addDays('2028-02-28', 1)).toBe('2028-02-29');
  });

  it('lays out a month with Monday first', () => {
    const weeks = weeksOf('2026-12-20');
    expect(weeks[0]).toEqual([null, '2026-12-01', '2026-12-02', '2026-12-03', '2026-12-04', '2026-12-05', '2026-12-06']);
    expect(weeks.flat().filter(Boolean)).toHaveLength(31);
    expect(weeks.every((week) => week.length === 7)).toBe(true);
  });
});

describe('requests', () => {
  const answer = (status: number, body: unknown) =>
    new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });

  it('tries a creation again with the same key', async () => {
    const fetch = vi.fn().mockRejectedValueOnce(new TypeError('lost')).mockResolvedValueOnce(answer(200, { id: 1 }));
    vi.stubGlobal('fetch', fetch);
    await expect(api.create('/v1/meals', {})).resolves.toEqual({ id: 1 });
    const keys = fetch.mock.calls.map(([, request]) => request.headers['idempotency-key']);
    expect(keys[0]).toBe(keys[1]);
  });

  it('does not repeat other changes, and shows the reason of a refusal', async () => {
    const fetch = vi.fn().mockRejectedValue(new TypeError('lost'));
    vi.stubGlobal('fetch', fetch);
    await expect(api.post('/v1/plans/1/changes')).rejects.toMatchObject({ code: 'OFFLINE' });
    expect(fetch).toHaveBeenCalledTimes(1);
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(answer(409, { error: { code: 'DATE_FULL', message: 'penuh' } })));
    await expect(api.get('/v1/meals')).rejects.toEqual(new ApiError('penuh', 'DATE_FULL'));
  });
});

describe('failures a user can meet', () => {
  it('reports a lost connection after the second try, without a third', async () => {
    const fetch = vi.fn().mockRejectedValue(new TypeError('lost'));
    vi.stubGlobal('fetch', fetch);
    await expect(api.create('/v1/meals', {})).rejects.toMatchObject({ code: 'OFFLINE' });
    expect(fetch).toHaveBeenCalledTimes(2);
  });

  it('explains an error page that is not JSON, and never shows its text', async () => {
    const page = new Response('<h1>502 Bad Gateway</h1>', { status: 502, headers: { 'content-type': 'text/html' } });
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(page));
    await expect(api.get('/v1/meals')).rejects.toEqual(new ApiError('Layanan sedang tidak bisa dihubungi. Coba lagi', '502'));
  });
});

describe('page parts', () => {
  it('never treats recipe text as HTML', () => {
    expect(h('p', {}, '<img src=x onerror=alert(1)>').children).toHaveLength(0);
  });

  it('keeps the keyboard and opened details in place after a redraw', () => {
    const box = h('div');
    document.body.append(box);
    const parts = (text: string) => [h('button', { id: 'a' }, text), h('details', {}, h('summary', { id: 'd' }, 'Rincian'))];
    show(box, parts('A'));
    document.getElementById('a')?.focus();
    box.querySelector('details')?.setAttribute('open', '');
    show(box, parts('B'));
    expect(document.activeElement?.textContent).toBe('B');
    expect(box.querySelector('details')?.open).toBe(true);
  });

  it('ignores a second press while the first is running', async () => {
    document.body.append(h('p', { id: 'notice' }));
    const button = h('button');
    let done = () => {};
    const work = vi.fn(() => new Promise<void>((resolve) => { done = resolve; }));
    const first = busy(button, work);
    await busy(button, work);
    done();
    await first;
    expect(work).toHaveBeenCalledTimes(1);
  });

  it('reads steps in the forms the source uses', () => {
    expect(stepTexts([{ step: ' Rebus. ' }, 'Sajikan.', null, { a: { b: 'Aduk.' } }])).toEqual(['Rebus.', 'Sajikan.', 'Aduk.']);
  });
});

describe('catalog monitoring acceptance AC-25', () => {
  it('displays the age of the live version in hours', () => {
    expect(ageHours('2026-12-20T01:00:00Z', Date.parse('2026-12-20T05:59:00Z'))).toBe(4);
  });

  it('distinguishes fully accounted, missing and double-counted rows', () => {
    expect(rowBalance({ rows_read: 100, rows_loaded: 90, set_aside: 5, left_out: 5 })).toBe(0);
    expect(rowBalance({ rows_read: 100, rows_loaded: 88, set_aside: 5, left_out: 5 })).toBe(2);
    expect(rowBalance({ rows_read: 100, rows_loaded: 100, set_aside: 5, left_out: 5 })).toBe(-10);
  });
});
