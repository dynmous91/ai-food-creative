//! Turns recipes into a grocery list. Every line ends up in an item or in the excluded list.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::rules::{
    amount::{self, Amount, Quantity},
    lines::{LineKind, read_amount},
    words::{UnitGroup, Words, normalize},
};

pub const CHECK_AISLE: &str = "Periksa resepnya";
const AS_WRITTEN_AISLE: &str = "Bahan lain";
const PRODUCT_AISLE: &str = "Produk bermerek";
const NOT_AN_INGREDIENT: &str = "bukan bahan";

/// An ingredient line as the pipeline stored it.
#[derive(Clone, Debug)]
pub struct StoredLine {
    pub kind: LineKind,
    pub concept: Option<i16>,
    pub quantity: Option<Quantity>,
    pub unit: Option<String>,
    pub variant: Option<String>,
    pub original: String,
    /// The local AI named the ingredient while the list was made. Nobody has approved it yet.
    pub by_ai: bool,
    /// What the local AI read this line as, when it was asked: `Some(None)` means not an ingredient.
    /// The rules decide; a different reading is shown so the user checks the recipe.
    pub ai_read: Option<Option<i16>>,
}

impl StoredLine {
    /// An unresolved line that the local AI named as `concept`. The AI only names the ingredient: the
    /// amount and unit are read from the line by the same rules as every other line.
    pub fn named_by_ai(&self, concept: i16, words: &Words) -> Self {
        let text = self.original.trim_start_matches(['-', '•', '*', ' ']);
        let (quantity, unit, _) = read_amount(words, text);
        let (kind, unit) = match quantity {
            Some(_) => (LineKind::Item, Some(unit.unwrap_or_else(|| "buah".into()))),
            None => (LineKind::ToTaste, None),
        };
        Self {
            kind,
            concept: Some(concept),
            quantity,
            unit,
            variant: None,
            original: self.original.clone(),
            by_ai: true,
            ai_read: Some(Some(concept)),
        }
    }
}

pub struct Cooking<'a> {
    pub recipe_id: i32,
    pub recipe: &'a str,
    pub servings: i16,
    pub target: i16,
    pub lines: &'a [StoredLine],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    /// Identity, variant and brand. Ticks and notes follow it when a list is updated.
    pub key: String,
    pub name: String,
    pub category: String,
    /// Empty when the item is shown as the recipe wrote it.
    pub amounts: Vec<ItemAmount>,
    /// Nobody has confirmed what this line is, so it is neither scaled nor combined.
    pub check_recipe: bool,
    /// Named by the local AI, not yet by a reviewer. Lists saved before this existed have none.
    #[serde(default)]
    pub ai_matched: bool,
    /// The local AI read at least one of its lines as something else.
    #[serde(default)]
    pub ai_disagrees: bool,
    pub sources: Vec<ItemSource>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemAmount {
    /// Exact, such as "3/2".
    #[serde(flatten)]
    pub exact: ExactAmount,
    pub unit: String,
    /// Rounded for a kitchen, with its unit: "1 ½ sdm".
    pub display: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExactAmount {
    #[serde(with = "amount::as_text")]
    pub value: Amount,
    #[serde(with = "amount::as_text::optional", default, skip_serializing_if = "Option::is_none")]
    pub upper: Option<Amount>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemSource {
    pub recipe_id: i32,
    pub recipe: String,
    pub original: String,
    #[serde(with = "amount::as_text")]
    pub scaled_by: Amount,
    /// What the local AI read this line as, only when it differs from the rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_read: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Excluded {
    pub recipe_id: i32,
    pub original: String,
    pub reason: String,
}

/// Amounts that can be added together.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Sum {
    Weight,
    /// True while every amount so far was measured in spoons.
    Volume,
    Counted(String),
}

#[derive(Default)]
struct Draft {
    name: String,
    category: String,
    check_recipe: bool,
    ai_matched: bool,
    ai_disagrees: bool,
    sums: BTreeMap<Sum, (Quantity, bool)>,
    sources: Vec<ItemSource>,
}

/// `describe` gives the shown name and the aisle of an ingredient or product.
pub fn build(
    recipes: &[Cooking<'_>],
    words: &Words,
    describe: impl Fn(i16) -> (String, String),
) -> (Vec<Item>, Vec<Excluded>) {
    let mut drafts: BTreeMap<String, Draft> = BTreeMap::new();
    let mut excluded = Vec::new();
    for cooking in recipes {
        let scale = Amount::new(cooking.target.into(), cooking.servings.max(1).into());
        for line in cooking.lines {
            if line.kind == LineKind::Heading {
                excluded.push(Excluded {
                    recipe_id: cooking.recipe_id,
                    original: line.original.clone(),
                    reason: "judul atau tips".into(),
                });
                continue;
            }
            let written = || normalize(&line.original);
            let scaled = line.quantity.and_then(|quantity| quantity.scale(scale)).zip(line.unit.as_deref());
            let (key, name, category) = match (line.concept, scaled) {
                (Some(id), Some(_)) if line.kind != LineKind::Unresolved => {
                    let (name, aisle) = describe(id);
                    let aisle = if line.kind == LineKind::Product { PRODUCT_AISLE.into() } else { aisle };
                    match &line.variant {
                        Some(variant) => (format!("{id}|{variant}"), format!("{name} ({variant})"), aisle),
                        None => (id.to_string(), name, aisle),
                    }
                }
                // "Cream or evaporated milk": scaled on its own, never combined with another wording.
                (None, Some(_)) if line.kind == LineKind::Item => (
                    format!("text|{}|{}", cooking.recipe_id, written()),
                    line.original.clone(),
                    AS_WRITTEN_AISLE.into(),
                ),
                _ if line.kind == LineKind::Unresolved => {
                    (format!("check|{}", written()), line.original.clone(), CHECK_AISLE.into())
                }
                (concept, _) => {
                    let aisle = concept.map_or_else(|| AS_WRITTEN_AISLE.into(), |id| describe(id).1);
                    (format!("written|{}", written()), line.original.clone(), aisle)
                }
            };
            // An AI match is never added to an approved item of the same ingredient.
            let key = if line.by_ai { format!("ai|{key}") } else { key };
            let draft = drafts.entry(key).or_insert_with(|| Draft { name, category, ..Default::default() });
            draft.check_recipe |= line.kind == LineKind::Unresolved;
            draft.ai_matched |= line.by_ai;
            let ai_read = match line.ai_read {
                Some(read) if line.kind != LineKind::Unresolved && read != line.concept => {
                    Some(read.map_or_else(|| NOT_AN_INGREDIENT.to_owned(), |id| describe(id).0))
                }
                _ => None,
            };
            draft.ai_disagrees |= ai_read.is_some();
            draft.sources.push(ItemSource {
                recipe_id: cooking.recipe_id,
                recipe: cooking.recipe.to_owned(),
                original: line.original.clone(),
                scaled_by: scale,
                ai_read,
            });
            if line.kind == LineKind::Unresolved {
                continue;
            }
            if let Some((quantity, unit)) = scaled {
                let (sum, quantity, spoon) = to_base(quantity, unit, words);
                draft
                    .sums
                    .entry(sum)
                    .and_modify(|(total, spoons)| {
                        *total = total.plus(quantity);
                        *spoons &= spoon;
                    })
                    .or_insert((quantity, spoon));
            }
        }
    }
    let mut items: Vec<Item> = drafts
        .into_iter()
        .map(|(key, draft)| Item {
            key,
            name: draft.name,
            category: draft.category,
            amounts: draft.sums.into_iter().map(|(sum, (total, spoons))| shown(sum, total, spoons)).collect(),
            check_recipe: draft.check_recipe,
            ai_matched: draft.ai_matched,
            ai_disagrees: draft.ai_disagrees,
            sources: draft.sources,
        })
        .collect();
    // Lines to check come last.
    items.sort_by(|a, b| (a.check_recipe, &a.category, &a.name).cmp(&(b.check_recipe, &b.category, &b.name)));
    (items, excluded)
}

fn to_base(quantity: Quantity, unit: &str, words: &Words) -> (Sum, Quantity, bool) {
    let counted = || (Sum::Counted(unit.to_owned()), quantity, false);
    let Some(details) = words.units.get(unit) else { return counted() };
    let sum = match details.group {
        Some(UnitGroup::Weight) => Sum::Weight,
        Some(UnitGroup::Volume) => Sum::Volume,
        None => return counted(),
    };
    match quantity.scale(details.size.into()) {
        Some(base) => (sum, base, details.spoon),
        None => counted(),
    }
}

fn shown(sum: Sum, total: Quantity, spoons: bool) -> ItemAmount {
    let at_least = |n: i64| total.low >= Amount::from(n);
    let (unit, size, by_measure) = match &sum {
        Sum::Weight if at_least(1000) => ("kg", 1000, false),
        Sum::Weight => ("g", 1, true),
        Sum::Volume if spoons && at_least(15) => ("sdm", 15, false),
        Sum::Volume if spoons => ("sdt", 5, false),
        Sum::Volume if at_least(1000) => ("l", 1000, false),
        Sum::Volume => ("ml", 1, true),
        Sum::Counted(unit) => (unit.as_str(), 1, false),
    };
    let (low, high) = (total.low / size, total.high.map(|high| high / size));
    let text = |amount: Amount| match unit {
        // Two decimals keep a kilogram accurate to 10 g.
        "kg" | "l" => {
            let hundredths = (amount * 100).round().to_integer();
            let text = format!("{},{:02}", hundredths / 100, hundredths % 100);
            text.trim_end_matches('0').trim_end_matches(',').to_owned()
        }
        _ => amount::display(amount, by_measure),
    };
    let display = match high {
        Some(high) => format!("{}–{} {unit}", text(low), text(high)),
        None => format!("{} {unit}", text(low)),
    };
    ItemAmount { exact: ExactAmount { value: low, upper: high }, unit: unit.to_owned(), display }
}

/// True if the new item needs more of anything than the old one.
pub fn needs_more(old: &Item, new: &Item, words: &Words) -> bool {
    let totals = |item: &Item| -> BTreeMap<Sum, Amount> {
        item.amounts
            .iter()
            .map(|amount| {
                let quantity = Quantity { low: amount.exact.value, high: amount.exact.upper };
                let (sum, base, _) = to_base(quantity, &amount.unit, words);
                (sum, base.top())
            })
            .collect()
    };
    let had = totals(old);
    totals(new).into_iter().any(|(sum, amount)| had.get(&sum).is_none_or(|before| amount > *before))
}

/// The list as plain text, for the user's own messaging app.
pub fn to_text<'a>(name: &str, needed: impl Iterator<Item = (&'a Item, Option<&'a str>)>) -> String {
    let mut text = name.to_owned();
    let mut aisle = "";
    for (item, note) in needed {
        if item.category != aisle {
            aisle = &item.category;
            text.push_str(&format!("\n\n{aisle}"));
        }
        let amounts: Vec<&str> = item.amounts.iter().map(|amount| amount.display.as_str()).collect();
        text.push_str(&format!("\n- {}", item.name));
        if !amounts.is_empty() {
            text.push_str(&format!(": {}", amounts.join(" + ")));
        }
        if let Some(note) = note {
            text.push_str(&format!(" ({note})"));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(
        kind: LineKind,
        concept: Option<i16>,
        amount: Option<(i64, i64)>,
        unit: &str,
        original: &str,
    ) -> StoredLine {
        StoredLine {
            kind,
            concept,
            quantity: amount.map(|(top, under)| Quantity::exact(Amount::new(top, under))),
            unit: amount.map(|_| unit.into()),
            variant: None,
            original: original.into(),
            by_ai: false,
            ai_read: None,
        }
    }

    fn item(concept: i16, amount: (i64, i64), unit: &str) -> StoredLine {
        line(LineKind::Item, Some(concept), Some(amount), unit, "as written")
    }

    fn words() -> Words {
        Words::load(std::path::Path::new("../catalog")).unwrap()
    }

    fn list(recipes: &[(i16, i16, Vec<StoredLine>)]) -> (Vec<Item>, Vec<Excluded>) {
        let cooking: Vec<_> = (1..)
            .zip(recipes)
            .map(|(id, (servings, target, lines))| Cooking {
                recipe_id: id,
                recipe: "r",
                servings: *servings,
                target: *target,
                lines,
            })
            .collect();
        build(&cooking, &words(), |id| (format!("i{id}"), "Aisle".into()))
    }

    fn amounts(recipes: &[(i16, i16, Vec<StoredLine>)]) -> Vec<String> {
        let (items, _) = list(recipes);
        items.iter().map(|i| i.amounts.iter().map(|a| a.display.clone()).collect::<Vec<_>>().join(" + ")).collect()
    }

    #[test]
    fn amounts_follow_the_servings() {
        assert_eq!(amounts(&[(2, 4, vec![item(1, (200, 1), "g")])]), ["400 g"]);
        assert_eq!(amounts(&[(4, 10, vec![item(1, (500, 1), "g")])]), ["1,25 kg"]);
        assert_eq!(amounts(&[(3, 1, vec![item(1, (1, 1), "buah")])]), ["⅓ buah"]);
    }

    #[test]
    fn br02_every_supported_target_serving_preserves_source_quantity() {
        for original in 1_i16..=20 {
            for target in [1_i16, 4, 10, 100] {
                let grams = i64::from(original) * 200;
                let expected_grams = i64::from(target) * 200;
                let (items, excluded) = list(&[(original, target, vec![item(1, (grams, 1), "g")])]);
                assert!(excluded.is_empty());
                assert_eq!(items.len(), 1);
                assert_eq!(items[0].sources.len(), 1);
                let amount = &items[0].amounts[0];
                let grams = match amount.unit.as_str() {
                    "g" => amount.exact.value,
                    "kg" => amount.exact.value * 1000,
                    other => panic!("unexpected unit {other}"),
                };
                assert_eq!(grams, Amount::from(expected_grams), "original={original}, target={target}");
                assert_eq!(items[0].sources[0].scaled_by, Amount::new(target.into(), original.into()));
            }
        }
    }

    #[test]
    fn only_convertible_units_are_added() {
        let carrots = [(4, 4, vec![item(1, (300, 1), "g")]), (4, 4, vec![item(1, (2, 1), "buah")])];
        assert_eq!(amounts(&carrots), ["300 g + 2 buah"]);
        assert_eq!(amounts(&[(4, 4, vec![item(1, (1, 2), "kg"), item(1, (250, 1), "g")])]), ["750 g"]);
        assert_eq!(amounts(&[(4, 4, vec![item(1, (2, 1), "sdm"), item(1, (3, 1), "sdt")])]), ["3 sdm"]);
        assert_eq!(amounts(&[(4, 4, vec![item(1, (2, 1), "sdm"), item(1, (100, 1), "ml")])]), ["130 ml"]);
    }

    #[test]
    fn variants_and_wordings_stay_apart() {
        let mut fillet = item(1, (100, 1), "g");
        fillet.variant = Some("fillet".into());
        assert_eq!(amounts(&[(4, 4, vec![item(1, (100, 1), "g"), fillet])]), ["100 g", "100 g"]);
        let salt = |text: &str| line(LineKind::ToTaste, Some(2), None, "", text);
        let (items, _) = list(&[
            (4, 8, vec![salt("Garam secukupnya"), salt("garam secukupnya")]),
            (4, 4, vec![salt("sejumput garam")]),
        ]);
        assert_eq!(
            items.iter().map(|i| (i.name.as_str(), i.sources.len())).collect::<Vec<_>>(),
            [("Garam secukupnya", 2), ("sejumput garam", 1)]
        );
        assert!(items.iter().all(|item| item.amounts.is_empty()));
    }

    #[test]
    fn unknown_lines_are_shown_and_headings_are_recorded() {
        let (items, excluded) = list(&[(
            2,
            4,
            vec![
                line(LineKind::Heading, None, None, "", "Garnish:"),
                line(LineKind::Unresolved, None, None, "", "1 blok misteri"),
                line(LineKind::Item, None, Some((100, 1)), "ml", "100 ml krim atau susu"),
            ],
        )]);
        assert_eq!(excluded[0].original, "Garnish:");
        assert_eq!((items[0].name.as_str(), items[0].amounts[0].display.as_str()), ("100 ml krim atau susu", "200 ml"));
        assert_eq!(
            (items[1].name.as_str(), items[1].check_recipe, items[1].amounts.len()),
            ("1 blok misteri", true, 0)
        );
    }

    #[test]
    fn a_range_stays_a_range_and_growth_is_noticed() {
        let mut range = item(1, (2, 1), "buah");
        range.quantity = Some(Quantity { low: 2.into(), high: Some(3.into()) });
        assert_eq!(amounts(&[(4, 8, vec![range])]), ["4–6 buah"]);
        let one = |grams| list(&[(4, 4, vec![item(1, (grams, 1), "g")])]).0.remove(0);
        assert!(needs_more(&one(900), &one(1100), &words()));
        assert!(!needs_more(&one(1100), &one(900), &words()));
    }

    #[test]
    fn f14_the_shared_text_has_every_needed_item_with_its_amounts_and_note() {
        let vague = line(LineKind::ToTaste, Some(2), None, "", "Garam secukupnya");
        let (items, _) = list(&[(4, 4, vec![item(1, (300, 1), "g"), item(1, (2, 1), "buah"), vague])]);
        let notes = [None, Some("beli yang segar")];
        let text = to_text("Minggu ini", items.iter().zip(notes));
        assert_eq!(text, "Minggu ini\n\nAisle\n- Garam secukupnya\n- i1: 300 g + 2 buah (beli yang segar)");
        assert_eq!(to_text("Semua sudah ada", std::iter::empty()), "Semua sudah ada");
    }

    #[test]
    fn ai_matches_use_rule_amounts_and_stay_apart_from_approved_items() {
        let unknown = line(LineKind::Unresolved, None, None, "", "- 200 g ayam kampung muda");
        let named = unknown.named_by_ai(1, &words());
        assert_eq!((named.kind, named.unit.as_deref(), named.by_ai), (LineKind::Item, Some("g"), true));
        let vague = line(LineKind::Unresolved, None, None, "", "ayam kampung secukupnya").named_by_ai(1, &words());
        assert_eq!((vague.kind, vague.quantity), (LineKind::ToTaste, None));

        let (items, _) = list(&[(2, 4, vec![item(1, (100, 1), "g"), named])]);
        let shown: Vec<_> =
            items.iter().map(|i| (i.name.as_str(), i.amounts[0].display.as_str(), i.ai_matched)).collect();
        assert_eq!(shown, [("i1", "200 g", false), ("i1", "400 g", true)]);
        assert!(items.iter().all(|item| !item.check_recipe));
    }

    #[test]
    fn a_different_ai_reading_is_shown_but_the_rules_decide() {
        let mut agrees = item(1, (100, 1), "g");
        agrees.ai_read = Some(Some(1));
        let mut differs = item(1, (50, 1), "g");
        differs.ai_read = Some(Some(2));
        let mut not_food = item(3, (1, 1), "buah");
        not_food.ai_read = Some(None);
        let (items, _) = list(&[(4, 4, vec![agrees, differs, not_food])]);
        assert_eq!((items[0].amounts[0].display.as_str(), items[0].ai_disagrees), ("150 g", true));
        let read: Vec<_> = items[0].sources.iter().map(|s| s.ai_read.as_deref()).collect();
        assert_eq!(read, [None, Some("i2")]);
        assert_eq!(items[1].sources[0].ai_read.as_deref(), Some("bukan bahan"));
    }

    #[test]
    fn ac9_brands_stay_apart_and_get_their_own_aisle() {
        let brand = |id| line(LineKind::Product, Some(id), Some((1, 1)), "bungkus", "1 bungkus");
        let (items, _) = list(&[(4, 8, vec![brand(7), brand(8), brand(7)])]);
        let shown: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.amounts[0].display.as_str())).collect();
        assert_eq!(shown, [("i7", "4 bungkus"), ("i8", "2 bungkus")]);
        assert!(items.iter().all(|item| item.category == PRODUCT_AISLE));
    }
}
