import { chooseUser, currentUser } from './api';
import { showCalendar } from './calendar';
import { busy, byId, h, notify } from './dom';
import { showGroceries } from './groceries';
import { hasUnsavedPlan, startPlan } from './plan';

const DEMO_USERS = 20;
const PAGES = ['buat', 'kalender', 'belanja'] as const;
type Page = (typeof PAGES)[number];

let nextList: string | null | undefined;

function openList(id: string): void {
  nextList = id;
  if (location.hash === '#belanja') void open('belanja');
  else location.hash = 'belanja';
}

async function open(page: Page): Promise<void> {
  for (const other of PAGES) {
    byId(`${other}-view`).hidden = other !== page;
    const link = document.querySelector(`nav a[href="#${other}"]`);
    if (other === page) link?.setAttribute('aria-current', 'page');
    else link?.removeAttribute('aria-current');
  }
  await busy(null, async () => {
    if (page === 'kalender') await showCalendar(openList);
    if (page === 'belanja') await showGroceries(nextList);
    nextList = undefined;
  });
  if (page !== 'buat' && hasUnsavedPlan()) notify('Rencana Anda belum disimpan. Kembali ke “Buat rencana” untuk menyimpannya.', 'bad');
}

const asked = (): Page => PAGES.find((page) => `#${page}` === location.hash) ?? 'buat';

const picker = byId<HTMLSelectElement>('user');
picker.append(...Array.from({ length: DEMO_USERS }, (_, at) => h('option', { value: at + 1 }, at + 1)));
picker.value = currentUser();
picker.addEventListener('change', () => {
  chooseUser(picker.value);
  location.reload();
});

window.addEventListener('hashchange', () => void open(asked()));
window.addEventListener('beforeunload', (event) => {
  if (hasUnsavedPlan()) event.preventDefault();
});

void busy(null, () => startPlan(openList)).then(() => open(asked()));
