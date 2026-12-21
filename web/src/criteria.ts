import type { Change, Criteria } from './api';

export const NUTRITION: Record<string, string> = {
  'high-protein': 'tinggi protein',
  'high-fiber': 'tinggi serat',
  'low-fat': 'rendah lemak',
};

export const noCriteria = (): Criteria => ({
  ingredients: [],
  categories: [],
  nutrition: null,
  products: [],
  maxMinutes: null,
  minMinutes: null,
  notSpicy: false,
  allowRepeats: false,
  wish: null,
});

/** The criteria in force as labels, each with the criteria that remain without it. */
export function labels(criteria: Criteria): { text: string; without: Criteria }[] {
  const found: { text: string; without: Criteria }[] = [];
  for (const field of ['ingredients', 'categories', 'products'] as const) {
    for (const name of criteria[field]) {
      found.push({ text: name, without: { ...criteria, [field]: criteria[field].filter((other) => other !== name) } });
    }
  }
  const add = (text: string, change: Partial<Criteria>) => found.push({ text, without: { ...criteria, ...change } });
  if (criteria.nutrition) add(NUTRITION[criteria.nutrition] ?? criteria.nutrition, { nutrition: null });
  if (criteria.maxMinutes) add(`paling lama ${criteria.maxMinutes} menit`, { maxMinutes: null });
  if (criteria.minMinutes) add(`paling sedikit ${criteria.minMinutes} menit`, { minMinutes: null });
  if (criteria.notSpicy) add('tanpa cabai', { notSpicy: false });
  if (criteria.allowRepeats) add('resep boleh berulang', { allowRepeats: false });
  if (criteria.wish) add(`“${criteria.wish}”`, { wish: null });
  return found;
}

/** An offered change in words. */
export function describe(change: Change): string {
  if (change.maxMinutes !== undefined) return change.maxMinutes ? `Waktu sampai ${change.maxMinutes} menit` : 'Tanpa batas waktu';
  if (change.minMinutes !== undefined) return 'Tanpa syarat masak lama';
  if (change.nutrition !== undefined) return 'Tanpa syarat gizi';
  if (change.products !== undefined) return 'Tanpa syarat produk';
  if (change.notSpicy !== undefined) return 'Boleh memakai cabai';
  if (change.addCategory) return `Tambah kategori ${change.addCategory}`;
  if (change.addIngredient) return `Tambah bahan ${change.addIngredient}`;
  if (change.days) return `Buat untuk ${change.days} hari saja`;
  return 'Resep boleh berulang di hari lain';
}

export function apply(criteria: Criteria, days: number, change: Change): { criteria: Criteria; days: number } {
  const { addCategory, addIngredient, days: fewer, ...fields } = change;
  return {
    days: fewer ?? days,
    criteria: {
      ...criteria,
      ...fields,
      categories: addCategory ? [...criteria.categories, addCategory] : criteria.categories,
      ingredients: addIngredient ? [...criteria.ingredients, addIngredient] : criteria.ingredients,
    },
  };
}
