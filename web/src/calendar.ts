import { api, type Meal } from './api';
import { button, byId, h, notify, show } from './dom';
import { addDays, isoDate, longDate, minutes, monthName, weeksOf } from './format';
import { openRecipe, pickRecipe } from './recipe';

const UPCOMING_DAYS = 31;

let view: 'list' | 'month' = 'list';
let month = isoDate(new Date()).slice(0, 7);
const chosen = new Set<string>();
let openList: (id: string) => void = () => undefined;

export async function showCalendar(whenListMade: (id: string) => void): Promise<void> {
  openList = whenListMade;
  const today = isoDate(new Date());
  const weeks = weeksOf(`${month}-01`);
  const monthDays = weeks.flat().filter((day) => day !== null);
  const [from, to] = view === 'list' ? [today, addDays(today, UPCOMING_DAYS)] : [monthDays[0] ?? today, monthDays.at(-1) ?? today];
  const { meals } = await api.get<{ meals: Meal[] }>(`/v1/meals?from=${from}&to=${to}`);
  const byDate = new Map<string, Meal[]>();
  for (const meal of meals) byDate.set(meal.date, [...(byDate.get(meal.date) ?? []), meal]);

  const choose = (next: typeof view) => button(next === 'list' ? 'Daftar' : 'Bulan', () => { view = next; return refresh(); },
    { id: `view-${next}`, 'aria-pressed': String(view === next) });
  show(
    byId('kalender-view'),
    h('section', { 'aria-labelledby': 'calendar-title' },
      h('div', { className: 'row' }, h('h1', { id: 'calendar-title' }, 'Kalender masakan'),
        h('div', { className: 'actions' }, choose('list'), choose('month'))),
      view === 'list' ? listView(byDate) : monthView(weeks, byDate),
      addMeal(today)),
    view === 'list' && byDate.size > 0 && listForm([...byDate.keys()]),
  );
}

const refresh = () => showCalendar(openList);

function listView(byDate: Map<string, Meal[]>): HTMLElement {
  if (!byDate.size) return h('p', { className: 'muted' }, 'Belum ada masakan dalam 31 hari ke depan. Buat rencana dulu, atau tambah satu resep.');
  return h('div', {}, [...byDate].map(([date, meals]) => h('article', { className: 'day' },
    h('h3', {}, longDate(date)),
    h('ul', { className: 'meals plain' }, meals.map(mealRow)))));
}

function mealRow(meal: Meal): HTMLElement {
  const change = async (fields: object, done: string) => {
    try {
      await api.patch(`/v1/meals/${meal.id}`, fields);
      notify(done);
    } finally {
      await refresh(); // After a refusal this also puts the earlier value back.
    }
  };
  const servings = h('input', { type: 'number', min: 1, max: 100, value: String(meal.servings), id: `servings-${meal.id}` });
  servings.addEventListener('change', () => void change({ servings: Number(servings.value) }, 'Porsi diubah.').catch(fail));
  const date = h('input', { type: 'date', min: isoDate(new Date()), value: meal.date, id: `date-${meal.id}` });
  date.addEventListener('change', () => void (date.value && change({ date: date.value }, `${meal.name} dipindahkan.`).catch(fail)));
  return h('li', {},
    h('div', {}, button(meal.name, () => openRecipe(meal.recipeId), { className: 'link', id: `open-${meal.id}` }),
      h('p', { className: 'muted' }, meal.available ? minutes(meal.minutes) : 'Resep ini sudah tidak tersedia. Ganti dengan resep lain.')),
    h('div', { className: 'actions' },
      h('label', {}, 'Porsi ', servings),
      h('label', {}, 'Tanggal ', date),
      button('Ganti', () => pickRecipe(`Ganti ${meal.name}`, (recipe) => change({ recipeId: recipe.id }, `Diganti dengan ${recipe.name}.`)),
        { id: `swap-${meal.id}`, 'aria-label': `Ganti ${meal.name}` }),
      button('Hapus', async () => {
        await api.delete(`/v1/meals/${meal.id}`);
        notify(`${meal.name} dihapus dari kalender.`);
        await refresh();
      }, { id: `remove-${meal.id}`, 'aria-label': `Hapus ${meal.name}` })));
}

const fail = (error: Error) => notify(error.message, 'bad');

function monthView(weeks: (string | null)[][], byDate: Map<string, Meal[]>): HTMLElement {
  const go = (step: number) => {
    const first = new Date(`${month}-01T00:00:00`);
    first.setMonth(first.getMonth() + step);
    month = isoDate(first).slice(0, 7);
    return refresh();
  };
  return h('div', {},
    h('div', { className: 'row' }, button('‹ Sebelumnya', () => go(-1), { id: 'month-before' }),
      h('h2', { 'aria-live': 'polite' }, monthName(`${month}-01`)), button('Berikutnya ›', () => go(1), { id: 'month-after' })),
    h('table', { className: 'month' },
      h('thead', {}, h('tr', {}, ['Sen', 'Sel', 'Rab', 'Kam', 'Jum', 'Sab', 'Min'].map((day) => h('th', { scope: 'col' }, day)))),
      h('tbody', {}, weeks.map((week) => h('tr', {}, week.map((date) => h('td', { className: date === isoDate(new Date()) ? 'today' : '' },
        date && h('span', { className: 'number' }, Number(date.slice(8))),
        date && h('ul', { className: 'plain' }, (byDate.get(date) ?? []).map((meal) =>
          h('li', {}, button(meal.name, () => openRecipe(meal.recipeId), { className: 'link' })))))))))));
}

function addMeal(today: string): HTMLElement {
  const date = h('input', { type: 'date', id: 'add-date', min: today, value: today });
  return h('div', { className: 'save' },
    h('label', { className: 'field' }, 'Tanggal', date),
    button('Tambah resep', () => pickRecipe(`Tambah resep untuk ${longDate(date.value || today)}`, async (recipe) => {
      await api.create('/v1/meals', { recipeId: recipe.id, date: date.value || today });
      notify(`${recipe.name} ditambahkan.`);
      await refresh();
    }), { id: 'add-meal' }));
}

function listForm(dates: string[]): HTMLElement {
  for (const date of chosen) if (!dates.includes(date)) chosen.delete(date);
  const name = h('input', { id: 'list-name', maxLength: 100, required: true, value: 'Belanja minggu ini' });
  const servings = h('input', { type: 'number', id: 'list-servings', min: 1, max: 100, placeholder: 'sesuai rencana' });
  return h('section', { 'aria-labelledby': 'make-list-title' },
    h('h2', { id: 'make-list-title' }, 'Buat daftar belanja'),
    h('fieldset', {}, h('legend', {}, 'Untuk tanggal'),
      h('div', { className: 'chips' }, dates.map((date) => h('label', { className: 'chip' },
        h('input', {
          type: 'checkbox', checked: chosen.has(date),
          change: () => void (chosen.has(date) ? chosen.delete(date) : chosen.add(date)),
        }), longDate(date))))),
    h('div', { className: 'save' },
      h('label', { className: 'field' }, 'Nama daftar', name),
      h('label', { className: 'field' }, 'Porsi', servings),
      button('Buat daftar', async () => {
        if (!chosen.size) throw new Error('Pilih minimal satu tanggal.');
        const list = await api.create<{ id: string }>('/v1/grocery-lists', {
          name: name.value, dates: [...chosen].sort(), targetServings: servings.value ? Number(servings.value) : undefined,
        });
        chosen.clear();
        openList(list.id);
      }, { className: 'primary', id: 'make-list' })));
}
