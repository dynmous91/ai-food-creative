//! The plan checker and the basic method. Valid choices by the AI are kept; every other place is
//! filled by rule.

use std::collections::{HashSet, VecDeque};

use crate::catalog::Recipe;

#[derive(Clone, Debug)]
pub struct Day {
    /// Recipes already planned for this date.
    pub existing: HashSet<i32>,
    pub free: usize,
}

impl Day {
    pub fn new(existing: HashSet<i32>) -> Self {
        let free = super::RECIPES_A_DAY.min(super::RECIPES_A_DATE.saturating_sub(existing.len()));
        Self { existing, free }
    }
}

pub struct Filled {
    pub places: Vec<Vec<i32>>,
    /// How many of the AI's choices were kept, and whether any was refused or missing.
    pub kept: usize,
    pub corrected: bool,
}

/// `recipes` are in order of preference, and nothing outside them is ever used.
pub fn fill(recipes: &[&Recipe], days: &[Day], choices: &[Vec<i32>], allow_repeats: bool) -> Filled {
    let mut used = HashSet::new();
    let mut places: Vec<Vec<&Recipe>> = vec![Vec::new(); days.len()];
    let mut refused = false;
    for ((place, day), choices) in places.iter_mut().zip(days).zip(choices) {
        for choice in choices {
            let recipe = recipes.iter().find(|recipe| recipe.id == *choice);
            match recipe {
                Some(recipe) if place.len() < day.free && !day.existing.contains(choice) && used.insert(*choice) => {
                    place.push(recipe);
                }
                _ => refused = true,
            }
        }
    }
    let kept = used.len();

    for (place, day) in places.iter_mut().zip(days) {
        while place.len() < day.free {
            let usable = || recipes.iter().filter(|r| !used.contains(&r.id) && !day.existing.contains(&r.id));
            let varied = usable().find(|recipe| place.iter().all(|other| other.main != recipe.main));
            let Some(recipe) = varied.or_else(|| usable().next()) else { break };
            used.insert(recipe.id);
            place.push(recipe);
        }
    }
    exchange(recipes, days, &mut places, &mut used);
    if allow_repeats {
        // Only on different days, and only now that no new recipe is left.
        for (place, day) in places.iter_mut().zip(days) {
            let fits = |recipe: &&&Recipe, place: &[&Recipe]| {
                !day.existing.contains(&recipe.id) && place.iter().all(|other| other.id != recipe.id)
            };
            while place.len() < day.free {
                let Some(recipe) = recipes.iter().find(|recipe| fits(recipe, place)) else { break };
                place.push(recipe);
            }
        }
    }
    let places: Vec<Vec<i32>> = places.iter().map(|place| place.iter().map(|recipe| recipe.id).collect()).collect();
    let total: usize = places.iter().map(Vec::len).sum();
    Filled { places, kept, corrected: refused || kept < total }
}

/// A recipe left over because it is already planned on one date may fit another day, whose recipe can
/// then move on, until one reaches the empty place. Finds such a chain whenever there is one.
fn exchange<'a>(recipes: &[&'a Recipe], days: &[Day], places: &mut [Vec<&'a Recipe>], used: &mut HashSet<i32>) {
    let allowed = |recipe: &Recipe, day: usize| !days[day].existing.contains(&recipe.id);
    for empty in 0..days.len() {
        while places[empty].len() < days[empty].free {
            // For each day reached: the day its recipe would move to, and which recipe moves.
            let mut route: Vec<Option<(usize, usize)>> = vec![None; days.len()];
            let mut queue = VecDeque::from([empty]);
            let mut found = None;
            while let Some(day) = queue.pop_front() {
                let spare = recipes.iter().find(|recipe| !used.contains(&recipe.id) && allowed(recipe, day));
                if let Some(spare) = spare {
                    found = Some((day, *spare));
                    break;
                }
                for next in (0..days.len()).filter(|next| *next != empty) {
                    if route[next].is_none()
                        && let Some(at) = places[next].iter().position(|recipe| allowed(recipe, day))
                    {
                        route[next] = Some((day, at));
                        queue.push_back(next);
                    }
                }
            }
            let Some((mut day, mut moving)) = found else { break };
            used.insert(moving.id);
            while let Some((next, at)) = route[day] {
                moving = std::mem::replace(&mut places[day][at], moving);
                day = next;
            }
            places[empty].push(moving);
        }
    }
}

#[cfg(test)]
mod tests {
    use rand::{RngExt, SeedableRng, rngs::StdRng, seq::SliceRandom};

    use super::*;
    use crate::{
        catalog::Snapshot,
        planner::{
            alternatives,
            criteria::{Criteria, Filter},
            matching, vary,
        },
    };

    fn day(existing: &[i32]) -> Day {
        Day::new(existing.iter().copied().collect())
    }

    /// The largest number of places that can be filled, found by trying every route.
    fn best(recipes: &[&Recipe], days: &[Day]) -> usize {
        let places: Vec<usize> = days.iter().enumerate().flat_map(|(at, day)| vec![at; day.free]).collect();
        let mut holder: Vec<Option<usize>> = vec![None; places.len()];
        fn assign(
            at: usize,
            recipes: &[&Recipe],
            days: &[Day],
            places: &[usize],
            holder: &mut [Option<usize>],
            tried: &mut HashSet<usize>,
        ) -> bool {
            for place in 0..places.len() {
                if days[places[place]].existing.contains(&recipes[at].id) || !tried.insert(place) {
                    continue;
                }
                if holder[place].is_none_or(|other| assign(other, recipes, days, places, holder, tried)) {
                    holder[place] = Some(at);
                    return true;
                }
            }
            false
        }
        (0..recipes.len()).filter(|at| assign(*at, recipes, days, &places, &mut holder, &mut HashSet::new())).count()
    }

    #[test]
    fn random_plans_never_break_a_rule() {
        let mut random = StdRng::seed_from_u64(7);
        for _ in 0..3000 {
            let count = random.random_range(0..30);
            let facts: Vec<_> = (1..=count)
                .map(|id| {
                    let minutes = random.random_bool(0.9).then(|| random.random_range(5..90));
                    (id, random.random_range(1..4_i16), minutes, random.random_bool(0.2), &[][..])
                })
                .collect();
            let snapshot = Snapshot::for_tests(&facts);
            let filter = Filter {
                ingredients: random.random_bool(0.5).then(|| vec![1, 2]),
                max_minutes: random.random_bool(0.5).then_some(45),
                not_spicy: random.random_bool(0.5),
                ..Default::default()
            };
            let mut recipes = matching(&snapshot, &filter);
            // Checked against the facts, not through the filter itself.
            for (id, main, minutes, spicy, _) in &facts {
                let right = (filter.ingredients.is_none() || *main <= 2)
                    && (filter.max_minutes.is_none() || minutes.is_some_and(|m| m <= 45))
                    && !(filter.not_spicy && *spicy);
                assert_eq!(recipes.iter().any(|recipe| recipe.id == *id), right);
            }
            recipes.shuffle(&mut random);
            let days: Vec<Day> = (0..[1, 3, 7][random.random_range(0..3)])
                .map(|_| {
                    let planned = random.random_range(0..=5);
                    Day::new((0..planned).map(|_| random.random_range(1..31)).collect())
                })
                .collect();
            // Choices as a model might return them: repeated, unknown, too many.
            let choices: Vec<Vec<i32>> =
                days.iter().map(|_| (0..4).map(|_| random.random_range(0..40)).collect()).collect();
            let plan = fill(&recipes, &days, &choices, false);
            let all: Vec<i32> = plan.places.iter().flatten().copied().collect();
            assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len(), "no repeats");
            assert!(all.iter().all(|id| recipes.iter().any(|recipe| recipe.id == *id)), "only matching recipes");
            for (place, day) in plan.places.iter().zip(&days) {
                assert!(place.len() <= day.free && place.len() + day.existing.len() <= 5);
                assert!(place.iter().all(|id| !day.existing.contains(id)));
            }
            assert_eq!(all.len(), best(&recipes, &days), "no place is left empty without need");
        }
    }

    #[test]
    fn good_choices_are_kept_and_bad_ones_replaced() {
        let snapshot = Snapshot::for_tests(&[
            (1, 1, None, false, &[]),
            (2, 2, None, false, &[]),
            (3, 3, None, false, &[]),
            (4, 1, None, false, &[]),
        ]);
        let recipes = matching(&snapshot, &Filter::default());
        let good = fill(&recipes, &[day(&[])], &[vec![4, 2, 3]], false);
        assert_eq!((good.places, good.kept, good.corrected), (vec![vec![4, 2, 3]], 3, false));
        let bad = fill(&recipes, &[day(&[])], &[vec![4, 4, 99]], false);
        assert_eq!((bad.places, bad.kept, bad.corrected), (vec![vec![4, 2, 3]], 1, true));
    }

    #[test]
    fn repeats_need_permission_and_different_days() {
        let snapshot = Snapshot::for_tests(&[(1, 1, None, false, &[]), (2, 2, None, false, &[])]);
        let recipes = matching(&snapshot, &Filter::default());
        let days = [day(&[]), day(&[])];
        assert_eq!(fill(&recipes, &days, &[], false).places, [vec![1, 2], vec![]]);
        assert_eq!(fill(&recipes, &days, &[], true).places, [vec![1, 2], vec![1, 2]]);
    }

    #[test]
    fn shortages_offer_changes_with_correct_counts() {
        let facts: Vec<_> = (1..=12).map(|id| (id, 1, Some(if id <= 4 { 20 } else { 40 }), false, &[][..])).collect();
        let snapshot = Snapshot::for_tests(&facts);
        let criteria = Criteria { max_minutes: Some(25), ..Default::default() };
        let filter = criteria.filter(&snapshot).unwrap();
        let days = [day(&[]), day(&[]), day(&[])];
        // BR-01 / acceptance criterion 2: exactly four matches for nine places.
        let eligible = matching(&snapshot, &filter);
        let plan = fill(&eligible, &days, &[], false);
        let ids: HashSet<_> = plan.places.iter().flatten().copied().collect();
        assert_eq!(eligible.len(), 4);
        assert_eq!(days.iter().map(|day| day.free).sum::<usize>(), 9);
        assert_eq!(ids, HashSet::from([1, 2, 3, 4]));
        assert_eq!(plan.places.iter().map(Vec::len).sum::<usize>(), 4);
        let offers = alternatives(&snapshot, &criteria, &filter, &days);
        assert_eq!((offers[0].change.max_minutes, offers[0].adds, offers[0].would_fill), (Some(Some(45)), 8, true));
        assert!(offers.iter().any(|offer| offer.change.days == Some(1) && offer.would_fill));
        assert!(alternatives(&snapshot, &Criteria::default(), &Filter::default(), &days).is_empty());
    }

    #[test]
    fn the_same_request_gives_something_new() {
        let snapshot = Snapshot::for_tests(&[
            (1, 1, None, false, &[]),
            (2, 2, None, false, &[]),
            (3, 3, None, false, &[]),
            (4, 1, None, false, &[]),
        ]);
        let spare = matching(&snapshot, &Filter::default());
        let mut places = vec![vec![1, 2, 3]];
        vary(&mut places, &HashSet::from([3, 2, 1]), &spare, &[day(&[])]);
        assert_eq!(places, [vec![1, 2, 4]]);
    }
}
