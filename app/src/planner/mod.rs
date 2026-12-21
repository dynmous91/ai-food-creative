//! Finds recipes that meet every criterion, and arranges them into days.

pub mod changes;
pub mod criteria;
pub mod fill;

use std::collections::HashSet;

use serde::Serialize;

use crate::catalog::{Recipe, Snapshot};
use criteria::{Criteria, Filter};
use fill::{Day, fill};

pub const RECIPES_A_DAY: usize = 3;
pub const RECIPES_A_DATE: usize = 5;

/// One change that would give the user more recipes. It is never applied without their agreement.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Alternative {
    pub change: Change,
    /// How many more recipes would match.
    pub adds: usize,
    /// Whether the plan would then be complete.
    pub would_fill: bool,
}

/// What to change. Only the named fields are sent. `null` removes a criterion.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_minutes: Option<Option<i16>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_minutes: Option<Option<i16>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nutrition: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub products: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_spicy: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub add_category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub add_ingredient: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub days: Option<i16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_repeats: Option<bool>,
}

pub fn matching<'a>(snapshot: &'a Snapshot, filter: &Filter) -> Vec<&'a Recipe> {
    snapshot.recipes.iter().filter(|recipe| recipe.ready && filter.accepts(recipe)).collect()
}

/// How many places these recipes can fill.
pub fn capacity(recipes: &[&Recipe], days: &[Day], allow_repeats: bool) -> usize {
    fill(recipes, days, &[], allow_repeats).places.iter().map(Vec::len).sum()
}

const DURATIONS: [i16; 3] = [15, 25, 45];
const SUGGESTED_ADDITIONS: usize = 3;

/// Tries each change on its own. Only those that help are returned, the most helpful first.
pub fn alternatives(snapshot: &Snapshot, criteria: &Criteria, filter: &Filter, days: &[Day]) -> Vec<Alternative> {
    let needed: usize = days.iter().map(|day| day.free).sum();
    let now = matching(snapshot, filter);
    if capacity(&now, days, criteria.allow_repeats) >= needed {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut try_filter = |change: Change, changed: &Filter| {
        let recipes = matching(snapshot, changed);
        if recipes.len() > now.len() {
            found.push(Alternative {
                change,
                adds: recipes.len() - now.len(),
                would_fill: capacity(&recipes, days, criteria.allow_repeats) >= needed,
            });
        }
    };
    if let Some(limit) = criteria.max_minutes {
        for longer in DURATIONS.into_iter().filter(|minutes| *minutes > limit).map(Some).chain([None]) {
            let change = Change { max_minutes: Some(longer), ..Default::default() };
            try_filter(change, &Filter { max_minutes: longer, ..filter.clone() });
        }
    }
    if criteria.min_minutes.is_some() {
        let change = Change { min_minutes: Some(None), ..Default::default() };
        try_filter(change, &Filter { min_minutes: None, ..filter.clone() });
    }
    if criteria.nutrition.is_some() {
        let change = Change { nutrition: Some(None), ..Default::default() };
        try_filter(change, &Filter { nutrition: None, ..filter.clone() });
    }
    if !criteria.products.is_empty() {
        let change = Change { products: Some(Vec::new()), ..Default::default() };
        try_filter(change, &Filter { products: None, ..filter.clone() });
    }
    if criteria.not_spicy {
        let change = Change { not_spicy: Some(false), ..Default::default() };
        try_filter(change, &Filter { not_spicy: false, ..filter.clone() });
    }
    // "Also allow seasoning" helps nobody: only groups that are the main part of some dish.
    let main_groups: HashSet<i16> =
        snapshot.recipes.iter().filter_map(|recipe| snapshot.concepts.get(&recipe.main?)?.parent).collect();
    for (chosen, kind) in [(&filter.categories, "category"), (&filter.ingredients, "group")] {
        let Some(chosen) = chosen else { continue };
        let mut additions: Vec<(usize, i16)> = snapshot
            .concepts
            .iter()
            .filter(|(id, concept)| concept.kind == kind && !chosen.contains(id))
            .filter(|(id, _)| kind != "group" || main_groups.contains(id))
            .map(|(id, _)| {
                let wider = Some(chosen.iter().copied().chain([*id]).collect());
                let wider = if kind == "group" {
                    Filter { ingredients: wider, ..filter.clone() }
                } else {
                    Filter { categories: wider, ..filter.clone() }
                };
                (matching(snapshot, &wider).len(), *id)
            })
            .collect();
        additions.sort_by_key(|(count, id)| (std::cmp::Reverse(*count), *id));
        for (_, id) in additions.into_iter().take(SUGGESTED_ADDITIONS) {
            let name = Some(snapshot.name_of(Some(id)).to_owned());
            let wider: Option<Vec<i16>> = Some(chosen.iter().copied().chain([id]).collect());
            if kind == "group" {
                let change = Change { add_ingredient: name, ..Default::default() };
                try_filter(change, &Filter { ingredients: wider, ..filter.clone() });
            } else {
                let change = Change { add_category: name, ..Default::default() };
                try_filter(change, &Filter { categories: wider, ..filter.clone() });
            }
        }
    }
    found.sort_by_key(|alternative| std::cmp::Reverse(alternative.adds));

    // These two add no recipes, but they can complete the plan.
    let filled = capacity(&now, days, false);
    if !criteria.allow_repeats && capacity(&now, days, true) > filled {
        let would_fill = capacity(&now, days, true) >= needed;
        found.push(Alternative {
            change: Change { allow_repeats: Some(true), ..Default::default() },
            adds: 0,
            would_fill,
        });
    }
    for fewer in [3, 1].into_iter().filter(|fewer| *fewer < days.len()) {
        let part = &days[..fewer];
        let needed: usize = part.iter().map(|day| day.free).sum();
        if needed > 0 && capacity(&now, part, criteria.allow_repeats) >= needed {
            let change = Change { days: i16::try_from(fewer).ok(), ..Default::default() };
            found.push(Alternative { change, adds: 0, would_fill: true });
            break;
        }
    }
    found
}

/// Orders recipes by closeness to a wish. The flag is false if none is close enough to say so.
pub fn rank<'a>(recipes: &[&'a Recipe], wish: &[f32], closest_needed: f32) -> (Vec<&'a Recipe>, bool) {
    let mut scored: Vec<(f32, &Recipe)> =
        recipes.iter().map(|recipe| (Snapshot::similarity(recipe, wish).unwrap_or(-1.0), *recipe)).collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let close = scored.first().is_some_and(|(score, _)| *score >= closest_needed);
    (scored.into_iter().map(|(_, recipe)| recipe).collect(), close)
}

/// Replaces one recipe if a repeated request would otherwise give exactly the same ones.
pub fn vary(places: &mut [Vec<i32>], previous: &HashSet<i32>, spare: &[&Recipe], days: &[Day]) {
    let chosen: HashSet<i32> = places.iter().flatten().copied().collect();
    if chosen.is_empty() || chosen != *previous {
        return;
    }
    for (place, day) in places.iter_mut().zip(days) {
        let fresh = spare.iter().find(|recipe| !chosen.contains(&recipe.id) && !day.existing.contains(&recipe.id));
        if let (Some(last), Some(fresh)) = (place.last_mut(), fresh) {
            *last = fresh.id;
            return;
        }
    }
}
