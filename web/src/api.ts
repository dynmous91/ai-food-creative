export interface Criteria {
  ingredients: string[];
  categories: string[];
  nutrition: string | null;
  products: string[];
  maxMinutes: number | null;
  minMinutes: number | null;
  notSpicy: boolean;
  allowRepeats: boolean;
  wish: string | null;
}

export interface Change {
  maxMinutes?: number | null;
  minMinutes?: number | null;
  nutrition?: string | null;
  products?: string[];
  notSpicy?: boolean;
  addCategory?: string;
  addIngredient?: string;
  days?: number;
  allowRepeats?: boolean;
}

export interface Alternative {
  change: Change;
  adds: number;
  wouldFill: boolean;
}

export interface PlanRecipe {
  id: number;
  name: string;
  minutes?: number | null;
  servings?: number;
  matched?: string[];
  available: boolean;
  alreadyPlanned?: boolean;
}

export interface Plan {
  id: string;
  startDate: string;
  requestedDays: number;
  criteria: Criteria;
  matches: number;
  requested: number;
  filled: number;
  chosenBy: 'local-ai' | 'basic';
  wishMet: boolean | null;
  days: { date: string; existingMeals: number; emptyPlaces: number; recipes: PlanRecipe[] }[];
  canUndo: boolean;
  alternatives: Alternative[];
}

export interface Outcome {
  reply: string;
  changed: boolean;
  confirm?: { action: 'save_plan' | 'make_grocery_list'; servings?: number | null } | null;
  plan: Plan;
}

export interface Choice {
  id: string;
  name: string;
  count: number;
  available?: boolean;
}

export interface Options {
  days: number[];
  ingredients: Choice[];
  categories: Choice[];
  products: Choice[];
  nutrition: Choice[];
  durations: { maxMinutes?: number; minMinutes?: number; count: number }[];
}

export interface Meal {
  id: string;
  date: string;
  recipeId: number;
  name: string;
  servings: number;
  minutes: number | null;
  available: boolean;
}

export interface GroceryItem {
  id: number;
  name: string;
  category: string;
  amounts: { display: string }[];
  checkRecipe: boolean;
  /** Named by the local AI while the list was made; nobody has checked it yet. */
  aiMatched?: boolean;
  /** The local AI read one of its lines as something else; the amounts follow the rules. */
  aiDisagrees?: boolean;
  changed: boolean;
  problemReported: boolean;
  status: 'needed' | 'owned';
  note: string | null;
  sources: { recipeId: number; recipe: string; original: string; aiRead?: string }[];
}

export interface GroceryList {
  id: string;
  name: string;
  createdAt: string;
  planChanged: boolean;
  recipes: { recipeId: number; name: string; servings: number; date: string | null }[];
  excluded: { recipeId: number; original: string }[];
  items: GroceryItem[];
}

export interface Recipe {
  id: number;
  name: string;
  minutes: number | null;
  servings: number | null;
  description?: string;
  steps?: unknown;
  ingredients?: { text: string; heading: boolean }[];
}

export class ApiError extends Error {
  constructor(
    message: string,
    /** "OFFLINE" when no answer arrived. */
    readonly code: string,
  ) {
    super(message);
  }
}

const USER = 'pengguna';

export const currentUser = (): string => localStorage.getItem(USER) ?? '1';
export const chooseUser = (user: string): void => localStorage.setItem(USER, user);

async function send(method: string, path: string, body: unknown, headers: Record<string, string>): Promise<Response> {
  const request: RequestInit = { method, headers: { 'content-type': 'application/json', ...headers } };
  if (body !== undefined) request.body = JSON.stringify(body);
  try {
    return await fetch(path, request);
  } catch {
    throw new ApiError('Tidak bisa terhubung ke layanan. Coba lagi', 'OFFLINE');
  }
}

export async function call<T>(method: string, path: string, body?: unknown, headers: Record<string, string> = {}): Promise<T> {
  let response: Response;
  if (method === 'POST' && 'idempotency-key' in headers) {
    // The key makes a second try safe: the service does the work once.
    response = await send(method, path, body, headers).catch(() => send(method, path, body, headers));
  } else {
    response = await send(method, path, body, headers);
  }
  const text = await response.text();
  const isJson = response.headers.get('content-type')?.includes('json') ?? false;
  const answer: unknown = isJson && text ? JSON.parse(text) : text;
  if (response.ok) return answer as T;
  const error = (answer as { error?: { message: string; code: string } }).error;
  throw new ApiError(error?.message ?? 'Layanan sedang tidak bisa dihubungi. Coba lagi', error?.code ?? String(response.status));
}

const asUser = () => ({ 'x-demo-user': currentUser() });

export const api = {
  get: <T>(path: string) => call<T>('GET', path, undefined, asUser()),
  post: <T>(path: string, body: unknown = {}) => call<T>('POST', path, body, asUser()),
  /** For requests that create something the user keeps. */
  create: <T>(path: string, body: unknown) =>
    call<T>('POST', path, body, { ...asUser(), 'idempotency-key': crypto.randomUUID() }),
  patch: <T>(path: string, body: unknown) => call<T>('PATCH', path, body, asUser()),
  delete: (path: string) => call<string>('DELETE', path, undefined, asUser()),
};
