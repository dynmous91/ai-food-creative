import { api, currentUser, type Choice, type Criteria, type Options, type Outcome, type Plan } from './api';
import { apply, describe, labels, noCriteria } from './criteria';
import { busy, button, byId, h, notify, show } from './dom';
import { addDays, isoDate, longDate, minutes } from './format';
import { openRecipe } from './recipe';

let options: Options;
let criteria: Criteria = noCriteria();
let days = 3;
let start = isoDate(new Date());
let plan: Plan | null = null;
let saved = true;
let chatting = false;
let messages: { from: 'user' | 'app'; text: string }[] = [];
/** Opens the grocery list that was just made. */
let openList: (id: string) => void = () => undefined;

const draftKey = () => `rencana-${currentUser()}`;

export const hasUnsavedPlan = (): boolean => !saved && (plan?.filled ?? 0) > 0;

export async function startPlan(whenListMade: (id: string) => void): Promise<void> {
  openList = whenListMade;
  options = await api.get<Options>('/v1/options');
  const id = localStorage.getItem(draftKey());
  if (id) {
    // The draft is kept by the service, so a closed page loses nothing.
    const earlier = await api.get<Plan>(`/v1/plans/${id}`).catch(() => null);
    if (earlier && earlier.startDate >= isoDate(new Date())) setPlan(earlier, true);
  }
  show(
    byId('buat-view'),
    h('div', { className: 'columns' },
      h('div', {}, chatSection(), h('section', { id: 'form', 'aria-labelledby': 'form-title' })),
      h('section', { id: 'result', 'aria-labelledby': 'result-title' })),
  );
  renderForm();
  renderResult();
  countMatches();
}

function setPlan(next: Plan, isSaved = false): void {
  plan = next;
  saved = isSaved;
  ({ criteria, requestedDays: days, startDate: start } = next);
  localStorage.setItem(draftKey(), next.id);
}

function update(next: Plan): void {
  setPlan(next);
  renderForm();
  renderResult();
  countMatches();
}

// ---------------------------------------------------------------- choices

function renderForm(): void {
  const toggle = (field: 'ingredients' | 'categories' | 'products', name: string) => {
    const chosen = criteria[field];
    const next = chosen.includes(name) ? chosen.filter((other) => other !== name) : [...chosen, name];
    set({ [field]: next });
  };
  const chips = (field: 'ingredients' | 'categories' | 'products', choices: Choice[]) => {
    const known = new Set(choices.map((choice) => choice.name));
    const added = criteria[field].filter((name) => !known.has(name)).map((name) => ({ id: name, name, count: 0 }));
    return h('div', { className: 'chips' }, [...added, ...choices].map((choice) =>
      h('label', { className: 'chip' },
        h('input', {
          type: 'checkbox', id: `${field}-${choice.name}`, checked: criteria[field].includes(choice.name),
          change: () => toggle(field, choice.name),
        }),
        choice.name, choice.count > 0 && h('span', { className: 'count' }, choice.count))));
  };
  const radio = (name: string, label: string, checked: boolean, choose: () => void, disabled = false) =>
    h('label', { className: 'chip' },
      h('input', { type: 'radio', name, id: `${name}-${label}`, checked, disabled, change: choose }), label);

  show(
    byId('form'),
    h('h2', { id: 'form-title' }, 'Atau pilih sendiri'),
    h('form', { submit: (event: Event) => { event.preventDefault(); void make(byId<HTMLButtonElement>('make')); } },
      h('fieldset', {}, h('legend', {}, 'Untuk berapa hari?'),
        h('div', { className: 'chips' },
          options.days.map((count) => radio('days', `${count} hari`, days === count, () => { days = count; changed(); }))),
        h('label', { className: 'field' }, 'Mulai tanggal',
          h('input', {
            type: 'date', id: 'start', value: start, min: isoDate(new Date()), required: true,
            change: (event: Event) => { start = (event.target as HTMLInputElement).value || start; changed(); },
          }))),
      h('fieldset', {}, h('legend', {}, 'Bahan apa yang ingin dipakai?'), chips('ingredients', options.ingredients), ingredientSearch()),
      h('fieldset', {}, h('legend', {}, 'Jenis masakan apa?'), chips('categories', options.categories)),
      h('details', { open: hasMore() },
        h('summary', { id: 'more' }, 'Pilihan lain'),
        h('fieldset', {}, h('legend', {}, 'Waktu memasak'),
          h('div', { className: 'chips' },
            radio('time', 'bebas', !criteria.maxMinutes && !criteria.minMinutes, () => set({ maxMinutes: null, minMinutes: null })),
            options.durations.map(({ maxMinutes = null, minMinutes = null }) =>
              radio('time', maxMinutes ? `sampai ${maxMinutes} menit` : `${minMinutes} menit atau lebih`,
                criteria.maxMinutes === maxMinutes && criteria.minMinutes === minMinutes, () => set({ maxMinutes, minMinutes }))))),
        h('fieldset', {}, h('legend', {}, 'Gizi'),
          h('div', { className: 'chips' },
            radio('nutrition', 'bebas gizi', !criteria.nutrition, () => set({ nutrition: null })),
            options.nutrition.map((choice) =>
              radio('nutrition', choice.available ? choice.name : `${choice.name} (belum tersedia)`,
                criteria.nutrition === choice.id, () => set({ nutrition: choice.id }), !choice.available)))),
        options.products.length > 0 &&
          h('fieldset', {}, h('legend', {}, 'Produk bermerek'), chips('products', options.products)),
        h('label', { className: 'chip' },
          h('input', { type: 'checkbox', id: 'not-spicy', checked: criteria.notSpicy, change: () => set({ notSpicy: !criteria.notSpicy }) }),
          'Tanpa cabai'),
        h('label', { className: 'field' }, 'Suasana atau keinginan lain',
          h('input', {
            id: 'wish', maxLength: 200, value: criteria.wish ?? '', placeholder: 'misalnya: yang hangat untuk hari hujan',
            change: (event: Event) => set({ wish: (event.target as HTMLInputElement).value.trim() || null }),
          }))),
      h('p', { id: 'matches', role: 'status' }),
      h('button', { id: 'make', className: 'primary' }, plan?.filled ? 'Buat ulang rencana' : 'Buat rencana')),
  );
}

const hasMore = () =>
  Boolean(criteria.maxMinutes || criteria.minMinutes || criteria.nutrition || criteria.products.length || criteria.notSpicy || criteria.wish);

function set(change: Partial<Criteria>): void {
  criteria = { ...criteria, ...change };
  changed();
}

function changed(): void {
  renderForm();
  countMatches();
}

function ingredientSearch(): HTMLElement {
  const list = h('datalist', { id: 'ingredient-names' });
  const input = h('input', {
    id: 'ingredient', autocomplete: 'off',
    input: () => {
      if (!input.value.trim()) return;
      void api.get<{ ingredients: { name: string; matched: string }[] }>(`/v1/ingredients?q=${encodeURIComponent(input.value)}`)
        .then(({ ingredients }) => show(list, ingredients.map((found) => h('option', { value: found.name }))))
        .catch(() => undefined);
    },
    keydown: (event: KeyboardEvent) => { if (event.key === 'Enter') { event.preventDefault(); add(); } },
  });
  input.setAttribute('list', 'ingredient-names');
  const add = () => {
    const name = input.value.trim().toLowerCase();
    if (name && !criteria.ingredients.includes(name)) set({ ingredients: [...criteria.ingredients, name] });
  };
  return h('div', { className: 'row' }, h('label', { className: 'field' }, 'Bahan lain', input, list), button('Tambah', add, { id: 'add-ingredient' }));
}

const request = () => ({ ...criteria, days, startDate: start });

let counting: ReturnType<typeof setTimeout> | undefined;
let latestCount = 0;

/** Says how many recipes match before the user makes a plan. */
function countMatches(): void {
  clearTimeout(counting);
  const mine = ++latestCount;
  counting = setTimeout(async () => {
    let text: string;
    try {
      const found = await api.post<{ matches: number; requested: number }>('/v1/plans/matches', request());
      text = `${found.matches} resep cocok. Dibutuhkan ${found.requested}.`;
    } catch (error) {
      text = (error as Error).message;
    }
    if (mine === latestCount) byId('matches').textContent = text;
  }, 200);
}

async function make(pressed: HTMLButtonElement | null): Promise<void> {
  await busy(pressed, async () => {
    byId('result').setAttribute('aria-busy', 'true');
    notify('Sedang memilih masakan. Ini bisa memakan waktu sampai 10 detik.');
    try {
      // The same plan is replaced, so the conversation and Undo go on.
      update(await api.create<Plan>('/v1/plans', { ...request(), planId: plan?.id }));
      byId('result').scrollIntoView({ block: 'nearest' });
      notify(plan?.filled ? 'Rencana siap. Periksa dulu, lalu simpan.' : 'Tidak ada resep yang cocok.');
    } finally {
      byId('result').removeAttribute('aria-busy');
    }
  });
}

// ---------------------------------------------------------------- the plan

async function change(action: Record<string, unknown>): Promise<void> {
  if (!plan) return;
  const outcome = await api.post<Outcome>(`/v1/plans/${plan.id}/changes`, action);
  if (outcome.changed) update(outcome.plan);
  notify(outcome.reply);
}

function renderResult(): void {
  const title = h('h2', { id: 'result-title' }, 'Rencana Anda');
  const result = byId('result');
  if (!plan || (!plan.filled && !plan.canUndo && !plan.alternatives.length) || !plan.days.length) {
    show(result, title, h('p', { className: 'muted' }, 'Belum ada rencana. Tulis keinginan Anda, atau pilih sendiri kriterianya.'));
    return;
  }
  const current = plan;
  const chips = labels(current.criteria);
  show(
    result,
    h('div', { className: 'row' }, title,
      current.canUndo && button('Batalkan perubahan terakhir', () => change({ action: 'undo' }), { id: 'undo' })),
    h('p', {},
      current.filled < current.requested
        ? `${current.matches} resep cocok. Dibutuhkan ${current.requested}, terisi ${current.filled}.`
        : `${current.filled} masakan untuk ${current.requestedDays} hari.`,
      ' ', current.filled > 0 && (current.chosenBy === 'local-ai' ? 'Dipilih oleh AI lokal.' : 'Dibuat dengan cara dasar, tanpa AI.')),
    current.wishMet === false && h('p', {}, 'Tidak ada resep yang benar-benar dekat dengan keinginan Anda.'),
    chips.length > 0 && h('ul', { className: 'plain chips', 'aria-label': 'Kriteria yang berlaku' }, chips.map((label) =>
      h('li', {}, button(`${label.text} ✕`, async () => {
        criteria = label.without;
        await make(null);
      }, { className: 'chip', 'aria-label': `Hapus kriteria ${label.text}` })))),
    current.filled < current.requested && current.alternatives.length > 0 && h('div', { className: 'offer' },
      h('h3', {}, 'Supaya pilihannya lebih banyak'),
      h('ul', { className: 'plain' }, current.alternatives.map((offer) =>
        h('li', {}, button(describe(offer.change), async () => {
          ({ criteria, days } = apply(current.criteria, current.requestedDays, offer.change));
          await make(null);
        }), h('span', { className: 'muted' },
          [offer.adds > 0 && `+${offer.adds} resep`, offer.wouldFill && 'rencana menjadi lengkap'].filter(Boolean).join(', ')))))),
    current.days.map((day, at) => h('article', { className: 'day' },
      h('h3', {}, `Hari ${at + 1}: ${longDate(day.date)}`),
      day.existingMeals > 0 && h('p', { className: 'muted' }, `Sudah ada ${day.existingMeals} masakan di kalender pada tanggal ini.`),
      h('ol', { className: 'meals' }, day.recipes.map((recipe, index) => mealRow(current, at, index, recipe))),
      day.emptyPlaces > 0 && h('p', { className: 'muted' }, `${day.emptyPlaces} tempat masih kosong.`))),
    current.filled > 0 && saveForm(),
  );
}

function mealRow(current: Plan, day: number, place: number, recipe: Plan['days'][number]['recipes'][number]): HTMLElement {
  const target = { day: day + 1, place: place + 1 };
  const id = `meal-${day}-${place}`;
  const move = h('select', {
    id: `${id}-move`, 'aria-label': `Pindahkan ${recipe.name} ke hari lain`,
    change: () => void busy(null, async () => {
      const toDay = Number(move.value);
      move.value = '';
      await change({ action: 'move_meal', ...target, toDay });
    }),
  }, h('option', { value: '' }, 'Pindah…'),
    current.days.map((_, other) => other !== day && h('option', { value: other + 1 }, `ke hari ${other + 1}`)));
  return h('li', {},
    h('div', {},
      recipe.available
        ? button(recipe.name, () => openRecipe(recipe.id), { className: 'link', id: `${id}-open` })
        : h('strong', {}, recipe.name),
      h('p', { className: 'muted' },
        [recipe.available && minutes(recipe.minutes), recipe.alreadyPlanned && 'sudah ada di kalender', ...(recipe.matched ?? [])]
          .filter(Boolean).join(' · '))),
    h('div', { className: 'actions' },
      button('Ganti', () => change({ action: 'swap_meal', ...target }), { id: `${id}-swap`, 'aria-label': `Ganti ${recipe.name}` }),
      current.days.length > 1 && move,
      button('Hapus', () => change({ action: 'remove_meal', ...target }), { id: `${id}-remove`, 'aria-label': `Hapus ${recipe.name}` })));
}

function saveForm(): HTMLElement {
  const servings = h('input', { type: 'number', id: 'servings', min: 1, max: 100, placeholder: 'sesuai resep' });
  const wanted = () => (servings.value ? Number(servings.value) : undefined);
  return h('div', { className: 'save' },
    h('label', { className: 'field' }, 'Porsi untuk semua masakan', servings),
    button('Simpan ke kalender', () => save(false, wanted()), { id: 'save', className: 'primary' }),
    button('Simpan dan buat daftar belanja', () => save(true, wanted()), { id: 'save-list' }));
}

async function save(withList: boolean, servings?: number): Promise<void> {
  if (!plan) return;
  const current = plan;
  const { mealIds } = await api.create<{ mealIds: string[] }>('/v1/meals', { planId: current.id, servings });
  saved = true;
  notify('Rencana sudah disimpan ke kalender.');
  if (withList) {
    const last = addDays(current.startDate, current.requestedDays - 1);
    const name = `Belanja ${longDate(current.startDate)}${last === current.startDate ? '' : ` – ${longDate(last)}`}`;
    const list = await api.create<{ id: string }>('/v1/grocery-lists', { name, mealIds, targetServings: servings });
    openList(list.id);
    return;
  }
  update(await api.get<Plan>(`/v1/plans/${current.id}`));
  saved = true;
}

// ---------------------------------------------------------------- conversation

function chatSection(): HTMLElement {
  const input = h('input', { id: 'message', maxLength: 500, autocomplete: 'off', required: true });
  const example = (text: string) => button(text, () => { input.value = text; input.focus(); }, { className: 'chip' });
  return h('section', { 'aria-labelledby': 'chat-title' },
    h('h1', { id: 'chat-title' }, 'Mau masak apa?'),
    h('div', { id: 'chat', role: 'log', tabIndex: 0, 'aria-label': 'Percakapan' }),
    h('div', { className: 'chips' },
      ['3 hari, masakan cepat dengan ayam', 'ganti hari ke-2 jadi ikan', 'yang itu jangan terlalu pedas'].map(example)),
    h('form', {
      className: 'row',
      submit: (event: Event) => {
        event.preventDefault();
        const text = input.value.trim();
        if (text) void busy(byId<HTMLButtonElement>('send'), () => talk(text, input));
      },
    }, h('label', { className: 'field' }, 'Pesan Anda', input), h('button', { id: 'send', className: 'primary' }, 'Kirim')));
}

function renderChat(confirm?: Outcome['confirm']): void {
  const chat = byId('chat');
  show(chat,
    messages.map((message) => h('p', { className: message.from }, h('span', { className: 'visually-hidden' }, message.from === 'user' ? 'Anda: ' : 'Jawaban: '), message.text)),
    confirm && h('div', { className: 'actions' },
      button('Ya, simpan', async () => {
        await save(confirm.action === 'make_grocery_list', confirm.servings ?? undefined);
        renderChat();
      }, { className: 'primary' }),
      button('Tidak', () => renderChat())));
  chat.scrollTop = chat.scrollHeight;
}

async function talk(text: string, input: HTMLInputElement): Promise<void> {
  messages = [...messages, { from: 'user', text }];
  renderChat();
  try {
    if (!chatting) {
      const started = await api.post<{ plan: Plan }>('/v1/conversations', { planId: plan?.id });
      setPlan(started.plan, saved);
      chatting = true;
    }
    const outcome = await api.post<Outcome>(`/v1/conversations/${plan?.id}/messages`, { text });
    input.value = '';
    messages = [...messages, { from: 'app', text: outcome.reply }];
    if (outcome.changed) update(outcome.plan);
    renderChat(outcome.confirm);
  } catch (error) {
    messages = messages.slice(0, -1); // The text is still in the field, so it can be sent again.
    renderChat();
    throw error;
  }
}
