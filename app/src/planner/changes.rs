//! Changes to a plan that is not saved yet. The page's buttons and the local AI both use the same
//! fixed list of actions, and the rules here decide what each one does.

use chrono::NaiveDate;
use rand::{Rng, seq::IndexedRandom};
use serde::{Deserialize, Serialize};

use super::{
    RECIPES_A_DATE, alternatives,
    criteria::{Criteria, Unknown, nutrition_name},
    fill::Day,
    matching, rank,
};
use crate::{
    catalog::{Recipe, Snapshot},
    rules::words::{Words, contains_words, normalize, word_at},
};

const UNDO_STEPS: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    MakePlan,
    SwapMeal,
    AdjustMeal,
    RemoveMeal,
    MoveMeal,
    Explain,
    SavePlan,
    MakeGroceryList,
    Undo,
    Ask,
    Decline,
}

/// The same form as `contracts/ai/actions.answer.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Action {
    pub action: ActionKind,
    #[serde(default)]
    pub days: Option<i16>,
    #[serde(default)]
    pub ingredients: Vec<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub products: Vec<String>,
    #[serde(default)]
    pub nutrition: Option<String>,
    #[serde(default)]
    pub max_minutes: Option<i16>,
    #[serde(default)]
    pub min_minutes: Option<i16>,
    #[serde(default)]
    pub spicy: Option<bool>,
    #[serde(default)]
    pub wish: Option<String>,
    #[serde(default)]
    pub day: Option<usize>,
    #[serde(default)]
    pub place: Option<usize>,
    #[serde(default)]
    pub to_day: Option<usize>,
    #[serde(default)]
    pub servings: Option<i16>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Meal {
    pub recipe: i32,
    /// Wishes for this meal alone, such as "day 2 with fish". The plan's other criteria still hold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub only: Option<Criteria>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChosenBy {
    LocalAi,
    #[default]
    Basic,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Draft {
    pub days: Vec<Vec<Meal>>,
    /// Day and place of the meal changed last, so "that one" has a meaning.
    pub last: Option<(usize, usize)>,
    pub chosen_by: ChosenBy,
    /// False if no recipe was close to the wish.
    pub wish_met: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub start_date: NaiveDate,
    pub requested_days: i16,
    pub criteria: Criteria,
    pub draft: Draft,
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub state: State,
    /// Earlier states, the newest last.
    pub undo: Vec<State>,
}

/// What has to happen next.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// Nothing changed; tell the user this.
    Say(String),
    /// The plan changed as described.
    Changed(String),
    /// New criteria need a new menu.
    Propose(Criteria, i16),
    /// The user must confirm this first.
    ConfirmSave,
    ConfirmGroceryList(Option<i16>),
}

pub struct Context<'a> {
    pub snapshot: &'a Snapshot,
    /// What is already planned on each date of the plan.
    pub days: &'a [Day],
    /// The wish in the action as a vector, if it has one.
    pub wish: Option<&'a [f32]>,
    pub closest_needed: f32,
}

impl Plan {
    pub fn replace(&mut self, next: State) {
        self.undo.push(std::mem::replace(&mut self.state, next));
        if self.undo.len() > UNDO_STEPS {
            self.undo.remove(0);
        }
    }

    pub fn act(&mut self, action: &Action, context: &Context, random: &mut impl Rng) -> Step {
        use ActionKind::{
            AdjustMeal, Ask, Decline, Explain, MakeGroceryList, MakePlan, MoveMeal, RemoveMeal, SavePlan, SwapMeal,
            Undo,
        };
        match action.action {
            MakePlan => {
                let days = action.days.unwrap_or(self.state.requested_days);
                return Step::Propose(merged(&self.state.criteria, action), days);
            }
            Undo => {
                let Some(earlier) = self.undo.pop() else {
                    return Step::Say("Tidak ada perubahan yang bisa dibatalkan.".into());
                };
                self.state = earlier;
                return Step::Changed("Perubahan terakhir sudah dibatalkan.".into());
            }
            Decline => return Step::Say(declined(action.reason.as_deref())),
            _ => {}
        }
        if self.state.draft.days.iter().all(Vec::is_empty) {
            return Step::Say(
                "Belum ada rencana. Sebutkan untuk berapa hari dan ingin memasak dengan bahan apa.".into(),
            );
        }
        match action.action {
            SavePlan => return Step::ConfirmSave,
            MakeGroceryList => return Step::ConfirmGroceryList(action.servings),
            Ask if action.reason.as_deref() != Some("which_meal") => {
                return Step::Say(
                    "Saya belum paham maksudnya. Masakan mana yang ingin diubah, dan menjadi apa?".into(),
                );
            }
            _ => {}
        }
        let (day, place) = match self.target(action, context.snapshot) {
            Ok(target) => target,
            Err(question) => return Step::Say(question),
        };
        let mut next = self.state.clone();
        let step = match action.action {
            SwapMeal | AdjustMeal => swap(&mut next, (day, place), action, context, random),
            RemoveMeal => {
                let meal = next.draft.days[day].remove(place);
                next.draft.last = None;
                Step::Changed(format!(
                    "{} sudah dihapus dari hari ke-{}.",
                    name(context.snapshot, meal.recipe),
                    day + 1
                ))
            }
            MoveMeal => move_meal(&mut next, (day, place), action.to_day, context),
            Explain => Step::Say(explain(&next, (day, place), context.snapshot)),
            _ => Step::Say("Masakan mana yang dimaksud?".into()),
        };
        if matches!(step, Step::Changed(_)) {
            self.replace(next);
        }
        step
    }

    /// The meal an action is about, or a question if that is not clear.
    fn target(&self, action: &Action, snapshot: &Snapshot) -> Result<(usize, usize), String> {
        let days = &self.state.draft.days;
        let day = match (action.day, self.state.draft.last) {
            (Some(day), _) => day.checked_sub(1).filter(|day| *day < days.len()),
            (None, Some((day, place))) if action.place.is_none_or(|asked| asked == place + 1) => Some(day),
            (None, _) if days.len() == 1 => Some(0),
            (None, _) => {
                return Err(
                    "Masakan mana yang dimaksud? Sebutkan hari dan urutannya, misalnya \"hari 2, masakan 1\".".into()
                );
            }
        };
        let Some(day) = day else { return Err(format!("Rencana ini hanya untuk {} hari.", days.len())) };
        let meals = &days[day];
        if let Some(place) = action.place {
            return match place.checked_sub(1).filter(|place| *place < meals.len()) {
                Some(place) => Ok((day, place)),
                None => Err(format!("Hari ke-{} hanya punya {} masakan.", day + 1, meals.len())),
            };
        }
        match (self.state.draft.last, meals.len()) {
            (Some((last_day, place)), _) if last_day == day && place < meals.len() => Ok((day, place)),
            (_, 0) => Err(format!("Hari ke-{} belum punya masakan.", day + 1)),
            (_, 1) => Ok((day, 0)),
            _ => {
                let names = (1..).zip(meals).map(|(n, meal)| format!("{n}. {}", name(snapshot, meal.recipe)));
                Err(format!("Masakan mana di hari ke-{}? {}", day + 1, names.collect::<Vec<_>>().join("; ")))
            }
        }
    }
}

/// Earlier criteria stay until the user changes them.
fn merged(criteria: &Criteria, action: &Action) -> Criteria {
    let mut next = criteria.clone();
    let replace = |old: &mut Vec<String>, new: &Vec<String>| {
        if !new.is_empty() {
            old.clone_from(new);
        }
    };
    replace(&mut next.ingredients, &action.ingredients);
    replace(&mut next.categories, &action.categories);
    replace(&mut next.products, &action.products);
    if action.nutrition.is_some() {
        next.nutrition.clone_from(&action.nutrition);
    }
    if action.max_minutes.is_some() || action.min_minutes.is_some() {
        (next.max_minutes, next.min_minutes) = (action.max_minutes, action.min_minutes);
    }
    if let Some(spicy) = action.spicy {
        next.not_spicy = !spicy;
    }
    if action.wish.as_ref().is_some_and(|wish| !wish.trim().is_empty()) {
        next.wish.clone_from(&action.wish);
    }
    next
}

/// What follows these words in a swap is the new meal; what comes before is the old one.
const NEW_MEAL: [&str; 9] = ["jadi", "menjadi", "dengan", "pakai", "pake", "with", "for", "to", "into"];
const NOT: [&str; 12] =
    ["tanpa", "jangan", "bukan", "tidak", "nggak", "gak", "kecuali", "alergi", "no", "not", "without", "except"];

/// Approved words in the message decide before the model does: "cepat" means 25 minutes or less, and
/// "beef" is daging sapi. A small model sometimes forgets or changes them.
pub fn apply_words(message: &str, snapshot: &Snapshot, words: &Words, action: &mut Action) {
    // "seratnya" is "serat" with an ending.
    let message = normalize(message)
        .split(' ')
        .map(|word| word.strip_suffix("nya").filter(|stem| stem.len() > 3).unwrap_or(word))
        .collect::<Vec<_>>()
        .join(" ");
    let mut foods: Vec<(usize, &str)> = vec![];
    let new_meal = match action.action {
        ActionKind::SwapMeal => {
            let after = |word: &&str| word_at(&message, word).map(|at| at + word.len());
            // "ganti opor ayam jadi ikan", or only "hari 2 ganti ikan".
            let starts = NEW_MEAL.iter().filter_map(after).min();
            starts.or_else(|| ["diganti", "ganti"].iter().find_map(after)).unwrap_or(message.len())
        }
        _ => 0,
    };
    // Seasoning is in nearly every dish, so only groups that can be a main ingredient count.
    let main_food = |id: i16| {
        let concept = &snapshot.concepts[&id];
        let group = match concept.kind.as_str() {
            "group" => Some(concept),
            "ingredient" => concept.parent.map(|parent| &snapshot.concepts[&parent]),
            _ => None,
        };
        group.and_then(|group| words.groups.get(&group.name)).is_some_and(|group| group.main)
    };
    for (name, ids) in snapshot.approved_names() {
        for id in ids {
            let concept = &snapshot.concepts[id];
            if concept.kind == "everyday" && contains_words(&message, name) {
                let Some(meaning) = words.everyday.get(&concept.name) else { continue };
                if action.max_minutes.is_none() && action.min_minutes.is_none() {
                    action.max_minutes = meaning.max_minutes;
                }
                if meaning.not_spicy {
                    action.spicy = Some(false);
                }
                if meaning.nutrition.is_some() {
                    action.nutrition.clone_from(&meaning.nutrition);
                }
                // "banyak serat" is not an ingredient, even if the model says so.
                action.ingredients.retain(|food| !contains_words(name, &normalize(food)));
            } else if main_food(*id)
                && let Some(at) = word_at(&message[new_meal..], name)
                && !message[..new_meal + at].split_whitespace().rev().take(2).any(|word| NOT.contains(&word))
            {
                foods.push((new_meal + at, name));
            }
        }
    }
    if matches!(action.action, ActionKind::MakePlan | ActionKind::SwapMeal) && !foods.is_empty() {
        // "daging sapi" is one food, not also "daging" and "sapi".
        let inside = |(at, name): &(usize, &str)| {
            foods.iter().any(|(start, longer)| {
                longer.len() > name.len() && *start <= *at && at + name.len() <= start + longer.len()
            })
        };
        let mut found: Vec<_> = foods.iter().filter(|food| !inside(food)).copied().collect();
        found.sort_unstable();
        found.dedup();
        action.ingredients = found.into_iter().take(6).map(|(_, name)| name.to_owned()).collect();
    }
}

fn swap(
    state: &mut State,
    (day, place): (usize, usize),
    action: &Action,
    context: &Context,
    random: &mut impl Rng,
) -> Step {
    let snapshot = context.snapshot;
    let old = state.draft.days[day][place].clone();
    let wanted = merged(old.only.as_ref().unwrap_or(&state.criteria), action);
    let filter = match wanted.filter(snapshot) {
        Ok(filter) => filter,
        Err(unknown) => return Step::Say(not_known(&unknown)),
    };
    let in_plan = |recipe: &Recipe| state.draft.days.iter().flatten().any(|meal| meal.recipe == recipe.id);
    let all = matching(snapshot, &filter);
    let options: Vec<&Recipe> =
        all.into_iter().filter(|recipe| !in_plan(recipe) && !context.days[day].existing.contains(&recipe.id)).collect();
    let chosen = match context.wish {
        Some(wish) => rank(&options, wish, context.closest_needed).0.first().copied(),
        None => options.choose(random).copied(),
    };
    let Some(recipe) = chosen else {
        let mut reply =
            format!("Tidak ada resep lain yang cocok dengan {}, jadi rencana tidak diubah.", described(&wanted));
        let offers =
            alternatives(snapshot, &wanted, &filter, &[Day { existing: Default::default(), free: usize::MAX }]);
        let longer = offers.iter().filter_map(|offer| Some((offer.change.max_minutes?, offer.adds)));
        if let Some((minutes, adds)) = longer.min_by_key(|(minutes, _)| minutes.unwrap_or(i16::MAX)) {
            let limit =
                minutes.map_or_else(|| "tanpa batas waktu".into(), |m| format!("jika waktunya sampai {m} menit"));
            reply.push_str(&format!(" Ada {adds} resep lagi {limit}."));
        }
        return Step::Say(reply);
    };
    let only = (wanted != state.criteria).then_some(wanted.clone());
    state.draft.days[day][place] = Meal { recipe: recipe.id, only };
    state.draft.last = Some((day, place));
    let minutes = recipe.minutes.map(|minutes| format!(" ({minutes} menit)")).unwrap_or_default();
    let mut reply = format!(
        "Hari ke-{}, masakan {} sekarang {}{minutes}, menggantikan {}.",
        day + 1,
        place + 1,
        recipe.name,
        name(snapshot, old.recipe)
    );
    if action.spicy == Some(false) {
        reply.push_str(" Resep ini tidak berlabel pedas dan tidak memakai cabai.");
    }
    Step::Changed(reply)
}

fn move_meal(state: &mut State, (day, place): (usize, usize), to: Option<usize>, context: &Context) -> Step {
    let Some(to) = to.and_then(|to| to.checked_sub(1)).filter(|to| *to < state.draft.days.len() && *to != day) else {
        return Step::Say("Dipindahkan ke hari ke berapa?".into());
    };
    let meal = state.draft.days[day][place].clone();
    let planned = &context.days[to].existing;
    if planned.contains(&meal.recipe) || state.draft.days[to].iter().any(|other| other.recipe == meal.recipe) {
        return Step::Say(format!("Resep itu sudah ada di hari ke-{}.", to + 1));
    }
    if planned.len() + state.draft.days[to].len() >= RECIPES_A_DATE {
        return Step::Say(format!("Hari ke-{} sudah berisi {RECIPES_A_DATE} resep.", to + 1));
    }
    state.draft.days[day].remove(place);
    let reply = format!("{} sudah dipindahkan ke hari ke-{}.", name(context.snapshot, meal.recipe), to + 1);
    state.draft.days[to].push(meal);
    state.draft.last = Some((to, state.draft.days[to].len() - 1));
    Step::Changed(reply)
}

/// Fixed wording with real data. The model never writes facts.
fn explain(state: &State, (day, place): (usize, usize), snapshot: &Snapshot) -> String {
    let meal = &state.draft.days[day][place];
    let Some(recipe) = snapshot.recipe(meal.recipe) else { return "Resep ini sudah tidak tersedia.".into() };
    let criteria = meal.only.as_ref().unwrap_or(&state.criteria);
    let matched = criteria.matched(recipe, snapshot);
    let mut text = match matched.is_empty() {
        true => format!("{} adalah resep resmi, dan tidak ada syarat khusus untuk rencana ini.", recipe.name),
        false => format!("{} sesuai dengan permintaan Anda: {}.", recipe.name, matched.join(", ")),
    };
    let main = snapshot.name_of(recipe.main);
    if !main.is_empty() {
        text.push_str(&format!(" Bahan utamanya {main}."));
    }
    text
}

fn declined(reason: Option<&str>) -> String {
    match reason {
        Some("medical") => {
            "Saya tidak bisa memastikan makanan aman untuk penyakit, alergi, atau diet tertentu. Tanyakan kepada dokter atau ahli gizi."
        }
        Some("not_allowed") => "Itu tidak bisa saya lakukan. Saya bisa menyusun menu dan daftar belanja.",
        _ => "Saya hanya bisa membantu soal menu masakan dan belanja bahannya.",
    }
    .into()
}

pub fn not_known(Unknown(words): &Unknown) -> String {
    let words: Vec<String> = words.iter().map(|word| format!("\"{word}\"")).collect();
    format!("{} tidak dikenal di katalog ini. Coba kata lain, atau pilih dari daftar.", words.join(" atau "))
}

/// The criteria in words, such as "ikan, paling lama 25 menit, tanpa cabai".
pub fn described(criteria: &Criteria) -> String {
    let mut parts = Vec::new();
    for names in [&criteria.ingredients, &criteria.categories, &criteria.products] {
        if !names.is_empty() {
            parts.push(names.join(" atau "));
        }
    }
    parts.extend(criteria.nutrition.as_deref().map(nutrition_name).map(str::to_owned));
    parts.extend(criteria.max_minutes.map(|minutes| format!("paling lama {minutes} menit")));
    parts.extend(criteria.min_minutes.map(|minutes| format!("paling sedikit {minutes} menit")));
    parts.extend(criteria.not_spicy.then(|| "tanpa cabai".to_owned()));
    if parts.is_empty() { "semua resep resmi".into() } else { parts.join(", ") }
}

fn name(snapshot: &Snapshot, recipe: i32) -> &str {
    snapshot.recipe(recipe).map_or("resep yang sudah tidak tersedia", |recipe| recipe.name.as_str())
}

#[cfg(test)]
mod tests {
    use rand::{SeedableRng, rngs::StdRng};
    use serde_json::json;

    use super::*;

    /// Recipes 1 to 9 are quick, 10 is quick and spicy, and 11 is slow.
    fn catalog() -> Snapshot {
        let facts: Vec<_> =
            (1..=11).map(|id| (id, 1_i16, Some(if id == 11 { 90 } else { 20 }), id == 10, &[][..])).collect();
        Snapshot::for_tests(&facts)
    }

    fn plan(days: &[&[i32]], criteria: Criteria) -> Plan {
        let meal = |recipe: &i32| Meal { recipe: *recipe, only: None };
        let draft = Draft { days: days.iter().map(|day| day.iter().map(meal).collect()).collect(), ..Draft::default() };
        let start_date = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
        Plan { state: State { start_date, requested_days: days.len() as i16, criteria, draft }, undo: vec![] }
    }

    fn quick() -> Criteria {
        Criteria { max_minutes: Some(25), not_spicy: true, ..Criteria::default() }
    }

    fn ids(plan: &Plan) -> Vec<Vec<i32>> {
        plan.state.draft.days.iter().map(|day| day.iter().map(|meal| meal.recipe).collect()).collect()
    }

    /// `calendar` holds what is already saved on each date.
    fn act(plan: &mut Plan, calendar: &[&[i32]], action: serde_json::Value) -> Step {
        let snapshot = catalog();
        let days: Vec<Day> = calendar.iter().map(|day| Day::new(day.iter().copied().collect())).collect();
        let context = Context { snapshot: &snapshot, days: &days, wish: None, closest_needed: 0.8 };
        plan.act(&serde_json::from_value(action).unwrap(), &context, &mut StdRng::seed_from_u64(7))
    }

    fn said(step: Step) -> String {
        match step {
            Step::Say(reply) => reply,
            other => panic!("expected an answer without a change, not {other:?}"),
        }
    }

    #[test]
    fn ac17_a_swap_changes_one_meal_and_keeps_every_other_criterion() {
        // Only 9 is left: 7 is in the plan, 8 is saved on that date, 10 is spicy and 11 is slow.
        let mut plan = plan(&[&[1, 2, 3], &[4, 5, 6], &[7]], quick());
        let step = act(&mut plan, &[&[], &[8], &[]], json!({"action": "swap_meal", "day": 2, "place": 1}));
        assert!(matches!(step, Step::Changed(_)), "{step:?}");
        assert_eq!(ids(&plan), [vec![1, 2, 3], vec![9, 5, 6], vec![7]]);
        assert_eq!((plan.state.criteria.clone(), plan.state.draft.last), (quick(), Some((1, 0))));
    }

    #[test]
    fn f5_a_swap_without_a_match_changes_nothing_and_never_loosens_a_criterion() {
        let mut plan = plan(&[&[1, 2, 3], &[4, 5, 6], &[7, 8, 9]], quick());
        let before = plan.state.clone();
        let reply = said(act(&mut plan, &[&[], &[], &[]], json!({"action": "swap_meal", "day": 1, "place": 1})));
        assert!(reply.contains("rencana tidak diubah"), "{reply}");
        assert_eq!((plan.state.clone(), plan.undo.len()), (before, 0));
    }

    #[test]
    fn ac17_an_unclear_or_impossible_target_gets_a_question() {
        let mut plan = plan(&[&[1, 2, 3], &[4], &[]], quick());
        let before = plan.state.clone();
        for (action, expected) in [
            (json!({"action": "swap_meal"}), "Masakan mana yang dimaksud?"),
            (
                json!({"action": "swap_meal", "day": 1}),
                "Masakan mana di hari ke-1? 1. recipe 1; 2. recipe 2; 3. recipe 3",
            ),
            (json!({"action": "remove_meal", "day": 4, "place": 1}), "hanya untuk 3 hari"),
            (json!({"action": "remove_meal", "day": 0, "place": 1}), "hanya untuk 3 hari"),
            (json!({"action": "remove_meal", "day": 2, "place": 2}), "hanya punya 1 masakan"),
            (json!({"action": "remove_meal", "day": 3}), "belum punya masakan"),
        ] {
            let reply = said(act(&mut plan, &[&[], &[], &[]], action.clone()));
            assert!(reply.contains(expected), "{action}: {reply}");
            assert_eq!((&plan.state, plan.undo.len()), (&before, 0));
        }
    }

    #[test]
    fn f6_moving_follows_the_limits_of_the_other_date() {
        let calendar: [&[i32]; 3] = [&[], &[8, 9], &[1]];
        let mut plan = plan(&[&[1, 2], &[4, 5, 6], &[7]], quick());
        let before = plan.state.clone();
        let mut go = |place: usize, to: usize| {
            act(&mut plan, &calendar, json!({"action": "move_meal", "day": 1, "place": place, "toDay": to}))
        };
        assert!(said(go(2, 2)).contains("sudah berisi 5 resep"), "two saved and three planned");
        assert!(said(go(1, 3)).contains("sudah ada di hari ke-3"), "saved there already");
        for nowhere in [0, 1, 4] {
            assert!(said(go(1, nowhere)).contains("Dipindahkan ke hari ke berapa?"), "{nowhere}");
        }
        assert!(matches!(go(2, 3), Step::Changed(_)));
        assert_eq!(ids(&plan), [vec![1], vec![4, 5, 6], vec![7, 2]]);
        assert_eq!(plan.undo, [before]);
    }

    #[test]
    fn ac19_every_change_can_be_undone_exactly_in_reverse_order() {
        let mut plan = plan(&[&[1, 2, 3], &[4, 5]], quick());
        let mut states = vec![plan.state.clone()];
        for action in [
            json!({"action": "swap_meal", "day": 1, "place": 2}),
            json!({"action": "adjust_meal", "day": 1, "place": 1, "maxMinutes": 60}),
            json!({"action": "remove_meal", "day": 1, "place": 3}),
            json!({"action": "move_meal", "day": 1, "place": 1, "toDay": 2}),
        ] {
            let step = act(&mut plan, &[&[], &[]], action.clone());
            assert!(matches!(step, Step::Changed(_)), "{action}: {step:?}");
            assert_ne!(Some(&plan.state), states.last());
            states.push(plan.state.clone());
        }
        states.pop();
        for earlier in states.into_iter().rev() {
            assert!(matches!(act(&mut plan, &[&[], &[]], json!({"action": "undo"})), Step::Changed(_)));
            assert_eq!(plan.state, earlier);
        }
        assert!(said(act(&mut plan, &[&[], &[]], json!({"action": "undo"}))).contains("Tidak ada perubahan"));
    }

    #[test]
    fn undo_keeps_the_newest_twenty_steps() {
        let mut plan = plan(&[&[1]], quick());
        for days in 1..=25 {
            let next = State { requested_days: days, ..plan.state.clone() };
            plan.replace(next);
        }
        assert_eq!(plan.undo.len(), UNDO_STEPS);
        assert_eq!((plan.undo[0].requested_days, plan.undo[19].requested_days), (5, 24));
    }

    #[test]
    fn ac19_saving_is_only_proposed_and_an_empty_plan_cannot_be_saved() {
        let mut full = plan(&[&[1]], quick());
        let before = full.state.clone();
        assert_eq!(act(&mut full, &[&[]], json!({"action": "save_plan"})), Step::ConfirmSave);
        let list = json!({"action": "make_grocery_list", "servings": 4});
        assert_eq!(act(&mut full, &[&[]], list), Step::ConfirmGroceryList(Some(4)));
        assert_eq!((full.state, full.undo.len()), (before, 0));
        let mut empty = plan(&[&[]], quick());
        assert!(said(act(&mut empty, &[&[]], json!({"action": "save_plan"}))).contains("Belum ada rencana"));
    }

    #[test]
    fn f18_new_criteria_replace_only_what_the_user_named() {
        let mut plan = plan(&[&[1]], Criteria { ingredients: vec!["ayam".into()], ..quick() });
        let step = act(&mut plan, &[&[]], json!({"action": "make_plan", "days": 7, "minMinutes": 60}));
        let wanted = Criteria { max_minutes: None, min_minutes: Some(60), ..plan.state.criteria.clone() };
        assert_eq!(step, Step::Propose(wanted, 7), "a new time replaces the old one, and the rest stays");
    }
}
