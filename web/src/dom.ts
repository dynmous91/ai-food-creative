type Child = Node | string | number | null | undefined | false;
type Props = Record<string, unknown>;

/** Makes an element. Functions become listeners; text is always text, never HTML. */
export function h<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Props = {},
  ...children: (Child | Child[])[]
): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(props)) {
    if (value === undefined || value === null || value === false) continue;
    if (typeof value === 'function') element.addEventListener(name, value as EventListener);
    else if (name in element && !name.includes('-')) (element as unknown as Props)[name] = value;
    else element.setAttribute(name, value === true ? '' : String(value));
  }
  for (const child of children.flat()) {
    if (child !== null && child !== undefined && child !== false) element.append(child instanceof Node ? child : String(child));
  }
  return element;
}

export function byId<T extends HTMLElement = HTMLElement>(id: string): T {
  const element = document.getElementById(id);
  if (!element) throw new Error(`#${id} is missing`);
  return element as T;
}

/** Replaces the content. The keyboard stays on the same control, and opened details stay open. */
export function show(container: HTMLElement, ...children: (Child | Child[])[]): void {
  const focused = container.contains(document.activeElement) ? document.activeElement?.id : '';
  const opened = [...container.querySelectorAll('details[open] > summary[id]')].map((summary) => summary.id);
  container.replaceChildren(...h('div', {}, ...children).childNodes);
  for (const id of opened) document.getElementById(id)?.parentElement?.setAttribute('open', '');
  if (focused) document.getElementById(focused)?.focus();
}

export function notify(text: string, kind: 'good' | 'bad' = 'good'): void {
  const notice = byId('notice');
  notice.textContent = text;
  notice.dataset.kind = kind;
}

/** Runs the work of one button: no second press meanwhile, and a failure is always shown. */
export async function busy(button: HTMLButtonElement | null, work: () => Promise<void>): Promise<void> {
  if (button?.getAttribute('aria-disabled') === 'true') return;
  button?.setAttribute('aria-disabled', 'true');
  try {
    notify('');
    await work();
  } catch (error) {
    notify(error instanceof Error ? error.message : 'Terjadi kesalahan. Coba lagi', 'bad');
  } finally {
    button?.removeAttribute('aria-disabled');
  }
}

export function button(label: string, work: () => Promise<void> | void, props: Props = {}): HTMLButtonElement {
  const element: HTMLButtonElement = h('button', { type: 'button', ...props }, label);
  element.addEventListener('click', () => void busy(element, async () => work()));
  return element;
}

export function dialog(title: string, ...content: (Child | Child[])[]): HTMLDialogElement {
  const box: HTMLDialogElement = h('dialog', { 'aria-label': title, close: () => box.remove() });
  box.append(
    h('div', { className: 'row' }, h('h2', {}, title), button('Tutup', () => box.close())),
    ...h('div', {}, ...content).childNodes,
  );
  document.body.append(box);
  box.showModal();
  return box;
}
