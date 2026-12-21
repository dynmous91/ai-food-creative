import { call } from './api';
import { button, byId, h, notify, show } from './dom';
import { ageHours, moment, rowBalance } from './format';

interface Line {
  lineText: string;
  waitingSince: string;
  suggestedBy: string;
  suggestion: { conceptId: number; name: string } | null;
  examples: { recipe: string; original: string }[];
  recipes: number;
}

interface Status {
  catalog: { version: number; activatedAt: string; recipes: number; ready: number; withoutVector: number } | null;
  runs: { run_id: number; started_at: string; result: string | null; rows_read: number; rows_loaded: number; set_aside: number; left_out: number }[];
  sync: Record<string, unknown> | null;
  linesWaiting: number;
  ai: { task: string; model: string; calls: number; cached: number; corrected: number; failed: number; input_tokens: number; output_tokens: number; busy_seconds: number }[];
  measures: Record<string, { times: number; total: number }>;
}

const RESULTS: Record<string, string> = {
  published: 'versi baru terbit', no_change: 'tidak ada perubahan', stopped: 'dihentikan, versi lama tetap dipakai',
  failed: 'gagal, versi lama tetap dipakai', running: 'sedang berjalan',
};
const MEASURES: Record<string, string> = {
  plans_started: 'Rencana dibuat', plans_saved: 'Rencana disimpan', lists_made: 'Daftar belanja dibuat', swaps: 'Masakan diganti',
  undo: 'Perubahan dibatalkan', chat_messages: 'Pesan percakapan', too_few_recipes: 'Pilihan kurang dari kebutuhan',
  unknown_words: 'Kata tidak dikenal', amount_problems: 'Laporan jumlah salah', wish_without_close_match: 'Keinginan tanpa resep yang dekat',
  list_items_to_check: 'Bahan yang perlu diperiksa',
};

const reviewer = byId<HTMLInputElement>('reviewer');
reviewer.value = localStorage.getItem('pemeriksa') ?? '';
reviewer.addEventListener('change', () => localStorage.setItem('pemeriksa', reviewer.value.trim()));

async function decide(line: Line, decision: string, conceptId?: number): Promise<void> {
  if (!reviewer.value.trim()) {
    reviewer.focus();
    throw new Error('Isi nama pemeriksa dulu.');
  }
  await call('POST', '/review/v1/decisions', { lineText: line.lineText, decision, conceptId }, { 'x-reviewer': reviewer.value.trim() });
  notify(`Keputusan untuk “${line.lineText}” disimpan.`);
  await load();
}

function row(line: Line, at: number): HTMLElement {
  let found: { conceptId: number; name: string }[] = [];
  const names = h('datalist', { id: `names-${at}` });
  const input = h('input', {
    id: `ingredient-${at}`, autocomplete: 'off', value: line.suggestion?.name ?? '',
    input: () => {
      void call<{ ingredients: typeof found }>('GET', `/review/v1/ingredients?q=${encodeURIComponent(input.value)}`)
        .then(({ ingredients }) => {
          found = ingredients;
          show(names, ingredients.map((item) => h('option', { value: item.name })));
        })
        .catch(() => undefined);
    },
  });
  input.setAttribute('list', `names-${at}`);
  const chosen = () => (input.value === line.suggestion?.name ? line.suggestion : found.find((item) => item.name === input.value));
  return h('li', {},
    h('div', {}, h('strong', {}, line.lineText),
      h('p', { className: 'muted' }, `${line.recipes} resep · menunggu sejak ${moment(line.waitingSince)}`,
        line.suggestion && ` · saran AI: ${line.suggestion.name}`),
      h('ul', {}, line.examples.map((example) => h('li', {}, `${example.recipe}: “${example.original}”`)))),
    h('div', { className: 'actions' },
      h('label', { className: 'field' }, 'Bahan ini adalah', input, names),
      button('Setujui', () => {
        const concept = chosen();
        if (!concept) throw new Error('Pilih bahan dari daftar.');
        return decide(line, 'isIngredient', concept.conceptId);
      }, { className: 'primary', id: `accept-${at}` }),
      button('Bukan bahan', () => decide(line, 'notIngredient'), { id: `not-${at}` }),
      button('Biarkan seperti tertulis', () => decide(line, 'keepAsWritten'), { id: `keep-${at}` })));
}

async function load(): Promise<void> {
  const [{ lines }, status] = await Promise.all([
    call<{ lines: Line[] }>('GET', '/review/v1/lines'),
    call<Status>('GET', '/review/v1/status'),
  ]);
  show(byId('queue'), lines.length
    ? h('ul', { className: 'meals plain' }, lines.map(row))
    : h('p', {}, 'Semua bahan sudah dikenali. Tidak ada yang perlu diperiksa.'));
  const { catalog } = status;
  // The table can be wider than a phone, so the keyboard must be able to reach and scroll it.
  const table = (title: string, head: string[], rows: (string | number)[][]) =>
    h('div', { className: 'scroll', tabIndex: 0, role: 'region', 'aria-label': title }, h('table', {},
    h('thead', {}, h('tr', {}, head.map((name) => h('th', { scope: 'col' }, name)))),
    h('tbody', {}, rows.map((cells) => h('tr', {}, cells.map((cell) => h('td', {}, cell)))))));
  show(
    byId('status'),
    catalog
      ? h('p', {}, `Katalog versi ${catalog.version}, aktif sejak ${moment(catalog.activatedAt)} (umur versi ${ageHours(catalog.activatedAt)} jam). ${catalog.ready} dari ${catalog.recipes} resep siap dipakai.`,
        catalog.withoutVector > 0 && ` ${catalog.withoutVector} resep belum bisa dicari berdasarkan suasana.`)
      : h('p', {}, 'Katalog belum pernah terbit.'),
    h('h3', {}, 'Pembaruan terakhir'),
    table('Pembaruan terakhir', ['Mulai', 'Hasil', 'Dibaca', 'Dimuat', 'Ditinjau', 'Dikecualikan', 'Selisih'], status.runs.map((run) =>
      [moment(run.started_at), RESULTS[run.result ?? 'running'] ?? String(run.result), run.rows_read,
        run.rows_loaded, run.set_aside, run.left_out, rowBalance(run)])),
    h('h3', {}, 'AI lokal hari ini'),
    status.ai.length
      ? table('AI lokal hari ini', ['Tugas', 'Model', 'Dipakai', 'Dari simpanan', 'Dikoreksi', 'Gagal', 'Token masuk', 'Token keluar', 'Detik'],
        status.ai.map((use) => [use.task, use.model, use.calls, use.cached, use.corrected, use.failed, use.input_tokens, use.output_tokens, use.busy_seconds]))
      : h('p', { className: 'muted' }, 'Belum dipakai hari ini.'),
    h('h3', {}, 'Pemakaian 7 hari'),
    table('Pemakaian 7 hari', ['Ukuran', 'Jumlah'], Object.entries(status.measures).filter(([name]) => name in MEASURES)
      .map(([name, value]) => [MEASURES[name] ?? name, name === 'list_items_to_check' ? value.total : value.times])),
  );
}

load().catch((error: Error) => notify(error.message, 'bad'));
