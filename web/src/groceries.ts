import { api, ApiError, currentUser, type GroceryItem, type GroceryList } from './api';
import { button, byId, dialog, h, notify, show } from './dom';
import { longDate, moment } from './format';
import { openRecipe } from './recipe';

let open: string | null = null;
let onlyRecipe = 0;

const keptKey = (id: string) => `daftar-${currentUser()}-${id}`;

export async function showGroceries(id: string | null = open): Promise<void> {
  if (id !== open) onlyRecipe = 0;
  open = id;
  if (open) {
    const { list, fresh } = await read(open);
    renderList(list, fresh);
  } else {
    await renderLists();
  }
}

/** A list that was opened before stays readable without a connection, and says so. */
async function read(id: string): Promise<{ list: GroceryList; fresh: boolean }> {
  try {
    const list = await api.get<GroceryList>(`/v1/grocery-lists/${id}`);
    localStorage.setItem(keptKey(id), JSON.stringify(list));
    return { list, fresh: true };
  } catch (error) {
    if (error instanceof ApiError && error.code === 'NOT_FOUND') {
      localStorage.removeItem(keptKey(id));
      open = null;
      throw error;
    }
    const kept = localStorage.getItem(keptKey(id));
    if (!kept) throw error;
    return { list: JSON.parse(kept) as GroceryList, fresh: false };
  }
}

async function renderLists(): Promise<void> {
  const { lists } = await api.get<{ lists: { id: string; name: string; createdAt: string; recipes: number; needed: number }[] }>('/v1/grocery-lists');
  show(
    byId('belanja-view'),
    h('section', { 'aria-labelledby': 'lists-title' },
      h('h1', { id: 'lists-title' }, 'Daftar belanja'),
      lists.length === 0 && h('p', { className: 'muted' }, 'Belum ada daftar. Simpan rencana, lalu buat daftar belanjanya.'),
      h('ul', { className: 'meals plain' }, lists.map((list) => h('li', {},
        h('div', {}, button(list.name, () => showGroceries(list.id), { className: 'link', id: `list-${list.id}` }),
          h('p', { className: 'muted' }, `${list.recipes} resep · ${list.needed} bahan belum ada · ${moment(list.createdAt)}`)))))),
  );
}

function renderList(list: GroceryList, fresh: boolean): void {
  const items = list.items.filter((item) => !onlyRecipe || item.sources.some((source) => source.recipeId === onlyRecipe));
  const groups = new Map<string, GroceryItem[]>();
  for (const item of items) groups.set(item.category, [...(groups.get(item.category) ?? []), item]);
  const path = `/v1/grocery-lists/${list.id}`;
  const recipes = [...new Map(list.recipes.map((recipe) => [recipe.recipeId, recipe.name]))];
  const filter = h('select', { id: 'only-recipe', change: () => { onlyRecipe = Number(filter.value); renderList(list, fresh); } },
    h('option', { value: 0 }, 'Semua resep'),
    recipes.map(([id, name]) => h('option', { value: id, selected: id === onlyRecipe }, name)));
  show(
    byId('belanja-view'),
    h('section', { 'aria-labelledby': 'list-title' },
      button('‹ Semua daftar', () => showGroceries(null), { id: 'all-lists' }),
      h('h1', { id: 'list-title' }, list.name),
      !fresh && h('p', { className: 'warning' }, 'Tidak tersambung. Ini salinan terakhir, belum diperbarui.'),
      list.planChanged && h('div', { className: 'offer' },
        h('p', {}, 'Rencana masakan berubah sejak daftar ini dibuat.'),
        button('Perbarui daftar', async () => {
          await api.post(`${path}/refresh`);
          notify('Daftar diperbarui. Tanda dan catatan tetap ada.');
          await showGroceries();
        }, { id: 'refresh' })),
      h('p', {}, `${list.items.filter((item) => item.status === 'needed').length} dari ${list.items.length} bahan belum ada.`),
      h('div', { className: 'save' },
        h('label', { className: 'field' }, 'Tampilkan', filter),
        button('Bagikan', () => share(list), { id: 'share' }),
        button('Ubah nama', () => rename(list), { id: 'rename' }),
        button('Hapus daftar', () => remove(list), { id: 'delete' })),
      [...groups].map(([category, members]) => h('div', { className: 'group' },
        h('h2', {}, category), h('ul', { className: 'plain items' }, members.map((item) => itemRow(list, item))))),
      h('details', {}, h('summary', {}, `${list.recipes.length} resep dalam daftar ini`),
        h('ul', {}, list.recipes.map((recipe) => h('li', {},
          button(recipe.name, () => openRecipe(recipe.recipeId), { className: 'link' }),
          ` ${recipe.servings} porsi${recipe.date ? `, ${longDate(recipe.date)}` : ''}`)))),
      list.excluded.length > 0 && h('details', {}, h('summary', {}, `${list.excluded.length} baris bukan bahan`),
        h('ul', {}, list.excluded.map((line) => h('li', {}, line.original))))),
  );
}

function itemRow(list: GroceryList, item: GroceryItem): HTMLElement {
  const path = `/v1/grocery-lists/${list.id}/items/${item.id}`;
  const change = async (fields: object) => {
    await api.patch(path, fields);
    await showGroceries();
  };
  const tick = h('input', { type: 'checkbox', id: `item-${item.id}`, checked: item.status === 'owned' });
  tick.addEventListener('change', () => {
    void change({ status: tick.checked ? 'owned' : 'needed' }).catch((error: Error) => {
      tick.checked = !tick.checked;
      notify(error.message, 'bad');
    });
  });
  const amounts = item.amounts.map((amount) => amount.display).join(' + ');
  return h('li', { className: item.status },
    h('label', { className: 'item' }, tick,
      h('span', {}, h('span', { className: 'name' }, item.name), amounts && `: ${amounts}`,
        h('span', { className: 'visually-hidden' }, ' (sudah punya)'))),
    (item.checkRecipe || item.aiMatched || item.aiDisagrees || item.changed || item.note || item.problemReported) && h('p', { className: 'muted' },
      [item.checkRecipe && 'periksa resepnya', item.aiMatched && 'dicocokkan AI, belum dicek', item.aiDisagrees && 'AI membaca berbeda, cek resepnya', item.changed && 'butuh lebih banyak dari sebelumnya', item.problemReported && 'masalah sudah dilaporkan', item.note && `catatan: ${item.note}`]
        .filter(Boolean).join(' · ')),
    h('details', {}, h('summary', { id: `why-${item.id}` }, 'Rincian', h('span', { className: 'visually-hidden' }, ` ${item.name}`)),
      item.aiMatched && h('p', {}, 'AI lokal mencocokkan baris resep ini dengan bahan di atas. Jumlahnya dihitung dari resep. Cocokkan dengan tulisan resep sebelum belanja.'),
      item.amounts.length > 1 && h('p', {}, 'Jumlah ini memakai ukuran yang tidak bisa dijumlahkan, jadi ditulis terpisah.'),
      item.aiDisagrees && h('p', {}, 'AI lokal membaca baris resep ini sebagai bahan lain. Daftar memakai aturan resep; cocokkan dengan tulisan resep sebelum belanja.'),
      h('ul', {}, item.sources.map((source) => h('li', {}, `${source.recipe}: “${source.original}”`, source.aiRead && ` (AI membaca: ${source.aiRead})`))),
      h('div', { className: 'actions' },
        button('Catatan', () => editNote(item, (note) => change({ note })), { id: `note-${item.id}` }),
        !item.problemReported && button('Laporkan jumlah yang salah', async () => {
          await change({ reportProblem: true });
          notify('Terima kasih. Laporan sudah dicatat.');
        }, { id: `report-${item.id}` }))));
}

function askText(title: string, label: string, value: string, limit: number, done: (text: string) => Promise<void>): void {
  const input = h('input', { value, maxLength: limit });
  const box = dialog(title, h('label', { className: 'field' }, label, input),
    button('Simpan', async () => {
      await done(input.value);
      box.close();
    }, { className: 'primary' }));
  input.focus();
}

const editNote = (item: GroceryItem, done: (note: string) => Promise<void>) =>
  askText(`Catatan untuk ${item.name}`, 'Catatan', item.note ?? '', 200, done);

const rename = (list: GroceryList) =>
  askText('Ubah nama daftar', 'Nama', list.name, 100, async (name) => {
    await api.patch(`/v1/grocery-lists/${list.id}`, { name });
    await showGroceries();
  });

function remove(list: GroceryList): void {
  const box = dialog(`Hapus “${list.name}”?`, h('p', {}, 'Daftar ini tidak bisa dikembalikan. Masakan di kalender tetap ada.'),
    button('Hapus', async () => {
      await api.delete(`/v1/grocery-lists/${list.id}`);
      localStorage.removeItem(keptKey(list.id));
      box.close();
      notify('Daftar dihapus.');
      await showGroceries(null);
    }));
}

/** Plain text of what is still needed, for the user's own messaging app. */
async function share(list: GroceryList): Promise<void> {
  const text = await api.get<string>(`/v1/grocery-lists/${list.id}/text`);
  if (navigator.share) {
    await navigator.share({ title: list.name, text }).catch(() => undefined); // The user closed it.
    return;
  }
  const area = h('textarea', { readOnly: true, rows: 12, value: text, 'aria-label': 'Teks daftar' });
  dialog('Bagikan daftar', area, button('Salin', async () => {
    await navigator.clipboard.writeText(text);
    notify('Daftar sudah disalin.');
  }, { className: 'primary' }));
}
