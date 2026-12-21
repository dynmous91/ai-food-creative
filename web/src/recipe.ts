import { api, type Recipe } from './api';
import { button, dialog, h, show } from './dom';
import { minutes } from './format';

/** The steps come from the source as a list, or as objects with text in them. */
export function stepTexts(steps: unknown): string[] {
  if (typeof steps === 'string') return steps.trim() ? [steps.trim()] : [];
  if (Array.isArray(steps)) return steps.flatMap(stepTexts);
  return steps && typeof steps === 'object' ? Object.values(steps).flatMap(stepTexts) : [];
}

export async function openRecipe(id: number): Promise<void> {
  const recipe = await api.get<Recipe>(`/v1/recipes/${id}`);
  dialog(
    recipe.name,
    h('p', { className: 'muted' }, `${minutes(recipe.minutes)} · ${recipe.servings ?? '?'} porsi`),
    recipe.description && h('p', {}, recipe.description),
    h('h3', {}, 'Bahan'),
    h('ul', {}, (recipe.ingredients ?? []).map((line) => h('li', { className: line.heading ? 'heading' : '' }, line.text))),
    h('h3', {}, 'Langkah'),
    h('ol', {}, stepTexts(recipe.steps).map((step) => h('li', {}, step))),
  );
}

/** Lets the user find one recipe by name. */
export function pickRecipe(title: string, chosen: (recipe: Recipe) => Promise<void>): void {
  const results = h('ul', { className: 'plain', 'aria-live': 'polite' });
  let latest = 0;
  const search = async (words: string) => {
    const mine = ++latest;
    const { recipes } = words.trim()
      ? await api.get<{ recipes: Recipe[] }>(`/v1/recipes?q=${encodeURIComponent(words.trim())}`)
      : { recipes: [] };
    if (mine !== latest) return; // A newer search has started.
    const pick = (recipe: Recipe) => button('Pilih', async () => {
      await chosen(recipe);
      box.close();
    }, { 'aria-label': `Pilih ${recipe.name}` });
    show(
      results,
      recipes.map((recipe) => h('li', { className: 'row' }, `${recipe.name} (${minutes(recipe.minutes)})`, pick(recipe))),
      words.trim() && !recipes.length && h('li', { className: 'muted' }, 'Tidak ada resep dengan nama itu.'),
    );
  };
  const input = h('input', { type: 'search', input: () => void search(input.value).catch(() => undefined) });
  const box = dialog(title, h('label', { className: 'field' }, 'Cari nama resep', input), results);
  input.focus();
}
