//! What the user asked for, and the one test that decides whether a recipe meets it.

use serde::{Deserialize, Serialize};

use crate::catalog::{Recipe, Snapshot};

/// The criteria in approved names, as sent by the page and stored with a plan.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Criteria {
    pub ingredients: Vec<String>,
    pub categories: Vec<String>,
    pub nutrition: Option<String>,
    pub products: Vec<String>,
    pub max_minutes: Option<i16>,
    pub min_minutes: Option<i16>,
    /// No spicy tag, and no chilli among the ingredients.
    pub not_spicy: bool,
    pub allow_repeats: bool,
    /// Free text. It orders the matching recipes and never adds one.
    pub wish: Option<String>,
}

/// Criteria as catalog numbers. `None` means any.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub ingredients: Option<Vec<i16>>,
    pub categories: Option<Vec<i16>>,
    pub nutrition: Option<Vec<i16>>,
    pub products: Option<Vec<i16>>,
    pub max_minutes: Option<i16>,
    pub min_minutes: Option<i16>,
    pub not_spicy: bool,
}

/// Words with no approved meaning. They are reported, never ignored.
#[derive(Debug, PartialEq, Eq)]
pub struct Unknown(pub Vec<String>);

impl Criteria {
    pub fn filter(&self, snapshot: &Snapshot) -> Result<Filter, Unknown> {
        let mut unknown = Vec::new();
        let mut find = |names: &[String], kinds: &[&str]| {
            let mut ids = Vec::new();
            for name in names {
                let found = snapshot.find(name, kinds);
                if found.is_empty() {
                    unknown.push(name.clone());
                }
                ids.extend(found);
            }
            (!names.is_empty()).then_some(ids)
        };
        let filter = Filter {
            ingredients: find(&self.ingredients, &["group", "ingredient"]),
            categories: find(&self.categories, &["category"]),
            nutrition: find(self.nutrition.as_slice(), &["category"]),
            products: find(&self.products, &["product"]),
            max_minutes: self.max_minutes,
            min_minutes: self.min_minutes,
            not_spicy: self.not_spicy,
        };
        if unknown.is_empty() { Ok(filter) } else { Err(Unknown(unknown)) }
    }

    /// Which of the criteria this recipe shows it meets, in the user's words.
    pub fn matched(&self, recipe: &Recipe, snapshot: &Snapshot) -> Vec<String> {
        let has =
            |name: &String, kinds: &[&str]| snapshot.find(name, kinds).iter().any(|id| recipe.concepts.contains(id));
        let mut matched: Vec<String> =
            self.ingredients.iter().filter(|name| has(name, &["group", "ingredient"])).cloned().collect();
        matched.extend(self.categories.iter().filter(|name| has(name, &["category"])).cloned());
        let nutrition = self.nutrition.iter().filter(|name| has(name, &["category"]));
        matched.extend(nutrition.map(|label| nutrition_name(label).to_owned()));
        matched.extend(self.products.iter().filter(|name| has(name, &["product"])).cloned());
        matched.extend(self.max_minutes.map(|minutes| format!("paling lama {minutes} menit")));
        matched.extend(self.min_minutes.map(|minutes| format!("paling sedikit {minutes} menit")));
        matched.extend(self.not_spicy.then(|| "tanpa cabai".to_owned()));
        matched
    }
}

/// Nutrition labels have fixed codes in the contracts. This is what users read.
pub fn nutrition_name(label: &str) -> &str {
    match label {
        "high-protein" => "tinggi protein",
        "high-fiber" => "tinggi serat",
        "low-fat" => "rendah lemak",
        other => other,
    }
}

impl Filter {
    /// Any answer to one question is enough, and every question must be met.
    pub fn accepts(&self, recipe: &Recipe) -> bool {
        let any = |wanted: &Option<Vec<i16>>| {
            wanted.as_ref().is_none_or(|ids| ids.iter().any(|id| recipe.concepts.contains(id)))
        };
        any(&self.ingredients)
            && any(&self.categories)
            && any(&self.nutrition)
            && any(&self.products)
            // A recipe without a known time cannot be promised to meet a time limit.
            && self.max_minutes.is_none_or(|limit| recipe.minutes.is_some_and(|minutes| minutes <= limit))
            && self.min_minutes.is_none_or(|limit| recipe.minutes.is_some_and(|minutes| minutes >= limit))
            && !(self.not_spicy && recipe.spicy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planner::matching;

    /// Concepts in these recipes: 1 and 2 are ingredients, 10 and 11 categories, 20 a product, 30 a nutrition label.
    fn catalog() -> Snapshot {
        Snapshot::for_tests(&[
            (1, 1, Some(15), false, &[10, 20, 30]),
            (2, 1, Some(16), true, &[10]),
            (3, 2, Some(59), false, &[11, 20]),
            (4, 2, Some(60), false, &[11, 30]),
            (5, 1, None, false, &[10, 20]),
        ])
    }

    fn accepted(filter: Filter) -> Vec<i32> {
        matching(&catalog(), &filter).iter().map(|recipe| recipe.id).collect()
    }

    #[test]
    fn br01_any_answer_to_one_question_and_every_question_must_be_met() {
        let any = Filter::default;
        assert_eq!(accepted(any()), [1, 2, 3, 4, 5]);
        assert_eq!(accepted(Filter { ingredients: Some(vec![1]), ..any() }), [1, 2, 5]);
        assert_eq!(accepted(Filter { ingredients: Some(vec![1, 2]), ..any() }), [1, 2, 3, 4, 5]);
        assert_eq!(accepted(Filter { categories: Some(vec![11]), ..any() }), [3, 4]);
        assert_eq!(accepted(Filter { products: Some(vec![20]), ..any() }), [1, 3, 5]);
        assert_eq!(accepted(Filter { nutrition: Some(vec![30]), ..any() }), [1, 4]);
        assert_eq!(accepted(Filter { not_spicy: true, ..any() }), [1, 3, 4, 5]);
        assert_eq!(accepted(Filter { ingredients: Some(vec![1]), products: Some(vec![20]), ..any() }), [1, 5]);
        let all = Filter {
            ingredients: Some(vec![1]),
            categories: Some(vec![10]),
            products: Some(vec![20]),
            nutrition: Some(vec![30]),
            max_minutes: Some(15),
            not_spicy: true,
            ..any()
        };
        assert_eq!(accepted(all), [1]);
        // A question whose answer matches nothing is not the same as a question that was not asked.
        assert_eq!(accepted(Filter { categories: Some(vec![]), ..any() }), [] as [i32; 0]);
    }

    #[test]
    fn br01_time_limits_include_their_boundary_and_never_an_unknown_time() {
        let most = |minutes| accepted(Filter { max_minutes: Some(minutes), ..Filter::default() });
        let least = |minutes| accepted(Filter { min_minutes: Some(minutes), ..Filter::default() });
        assert_eq!((most(14), most(15), most(16)), (vec![], vec![1], vec![1, 2]));
        assert_eq!((least(59), least(60), least(61)), (vec![3, 4], vec![4], vec![]));
        assert!(!most(i16::MAX).contains(&5), "a recipe without a time cannot promise one");
        assert!(!least(0).contains(&5));
    }
}
