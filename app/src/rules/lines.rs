//! Reads one ingredient line. What the rules do not recognise is kept as written, never guessed.

use std::collections::HashMap;

use super::{
    amount::{self, Quantity},
    words::{Words, contains_words, normalize},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Item,
    Heading,
    ToTaste,
    Product,
    Unresolved,
}

impl LineKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Item => "item",
            Self::Heading => "heading",
            Self::ToTaste => "to_taste",
            Self::Product => "product",
            Self::Unresolved => "unresolved",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Item, Self::Heading, Self::ToTaste, Self::Product, Self::Unresolved]
            .into_iter()
            .find(|kind| kind.as_str() == text)
    }
}

/// How an unresolved line was settled by a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Is(i16),
    NotAnIngredient,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    pub concept: Option<i16>,
    pub quantity: Option<Quantity>,
    pub unit: Option<String>,
    pub variant: Option<String>,
    pub preparation: Option<String>,
    pub original: String,
    /// The name without amount and preparation. Decisions are stored under it.
    pub phrase: String,
}

/// Everything needed to give a line its identity.
pub struct LineReader<'a> {
    pub words: &'a Words,
    /// Approved ingredient names.
    pub ingredients: &'a HashMap<String, i16>,
    pub products: &'a HashMap<String, i16>,
    pub decisions: &'a HashMap<String, Decision>,
}

impl LineReader<'_> {
    /// `mapped` holds the ingredients that the client's mapping lists for this recipe.
    pub fn read(&self, original: &str, mapped: &[(i16, &str)]) -> Line {
        let original = original.split_whitespace().collect::<Vec<_>>().join(" ");
        let text = original.trim_start_matches(['-', '•', '*', ' ']);
        let mut line = Line {
            kind: LineKind::Unresolved,
            concept: None,
            quantity: None,
            unit: None,
            variant: None,
            preparation: None,
            original: original.clone(),
            phrase: String::new(),
        };

        let (quantity, unit, rest) = self.read_amount(text);
        let (rest, size, mut notes) = split_notes(rest);
        let mut phrase = normalize(rest.trim_matches([' ', '.', ';', ':']));
        if quantity.is_none() && (text.ends_with(':') || self.words.lines.headings.contains(&phrase)) {
            line.kind = LineKind::Heading;
            line.phrase = phrase;
            return line;
        }

        let mut to_taste = false;
        for words in &self.words.lines.to_taste {
            if contains_words(&phrase, words) || contains_words(&notes.join(" "), words) {
                to_taste = true;
                phrase = normalize(&phrase.replace(words.as_str(), " "));
                notes.retain(|note| note != words);
            }
        }
        // "Minyak goreng" is an approved name, although "goreng" alone is a preparation.
        while !self.is_known(&phrase)
            && let Some(rest) = strip_ending(&phrase, &self.words.lines.preparations)
        {
            notes.push(phrase[rest.len()..].trim().to_owned());
            phrase = rest;
        }
        line.phrase.clone_from(&phrase);
        line.preparation = (!notes.is_empty()).then(|| notes.join(", "));

        let alternative = contains_words(&phrase, "atau") || phrase.contains('/');
        let Some((kind, concept, variant)) = self.identify(&phrase, mapped, alternative) else {
            return line; // Unresolved: no amount is stored, so nothing can scale or combine it.
        };
        line.concept = concept;
        line.variant = join(variant, size);
        line.kind = match (kind, quantity) {
            (LineKind::Heading, _) => return Line { kind: LineKind::Heading, variant: None, ..line },
            (_, None) => LineKind::ToTaste,
            (_, Some(_)) if to_taste => LineKind::ToTaste,
            (kind, Some(_)) => kind,
        };
        if line.kind != LineKind::ToTaste {
            line.quantity = quantity;
            // "2 wortel" counts pieces.
            line.unit = Some(unit.unwrap_or_else(|| "buah".into()));
        }
        line
    }

    fn is_known(&self, phrase: &str) -> bool {
        self.ingredients.contains_key(phrase)
            || self.products.contains_key(phrase)
            || self.decisions.contains_key(phrase)
    }

    /// The amount is usually first ("200 g ayam") and sometimes last ("ayam 200 g").
    fn read_amount<'t>(&self, text: &'t str) -> (Option<Quantity>, Option<String>, &'t str) {
        read_amount(self.words, text)
    }

    fn identify(
        &self,
        phrase: &str,
        mapped: &[(i16, &str)],
        alternative: bool,
    ) -> Option<(LineKind, Option<i16>, Option<String>)> {
        if let Some(id) = self.products.get(phrase) {
            return Some((LineKind::Product, Some(*id), None));
        }
        // 1. An approved name, possibly with an approved variant: "ayam fillet".
        let (mut name, mut variants) = (phrase.to_owned(), Vec::new());
        loop {
            if let Some(id) = self.ingredients.get(&name) {
                variants.reverse();
                return Some((LineKind::Item, Some(*id), (!variants.is_empty()).then(|| variants.join(" "))));
            }
            let Some(rest) = strip_ending(&name, &self.words.lines.variants) else { break };
            variants.push(name[rest.len()..].trim().to_owned());
            name = rest;
        }
        // 2. A person's decision.
        match self.decisions.get(phrase) {
            Some(Decision::Is(id)) => return Some((LineKind::Item, Some(*id), None)),
            Some(Decision::NotAnIngredient) => return Some((LineKind::Heading, None, None)),
            None => {}
        }
        // "Cream or evaporated milk" is scaled but has no single identity.
        if alternative {
            return Some((LineKind::Item, None, None));
        }
        // 3. Exactly one match in the client's mapping for this recipe. The extra words stay as a
        //    variant, so the line is never added to the plain ingredient.
        let mut matches = mapped.iter().filter(|(_, name)| contains_words(phrase, name));
        let (id, name) = matches.next()?;
        if matches.any(|(other, _)| other != id) {
            return None;
        }
        let variant = normalize(&phrase.replacen(name, " ", 1));
        Some((LineKind::Item, Some(*id), (!variant.is_empty()).then_some(variant)))
    }
}

/// The amount and unit of a line, and the text left. The amount is usually first ("200 g ayam") and
/// sometimes last ("ayam 200 g").
pub fn read_amount<'t>(words: &Words, text: &'t str) -> (Option<Quantity>, Option<String>, &'t str) {
    if let Some((quantity, rest)) = amount::read(text) {
        return match words.read_unit(rest) {
            Some((unit, rest)) => (Some(quantity), Some(unit.to_owned()), rest),
            None => (Some(quantity), None, rest),
        };
    }
    for (at, _) in text.match_indices(' ') {
        if let Some((quantity, rest)) = amount::read(&text[at + 1..])
            && let Some((unit, rest)) = words.read_unit(rest)
            && rest.trim().is_empty()
        {
            return (Some(quantity), Some(unit.to_owned()), &text[..at]);
        }
    }
    (None, None, text)
}

fn join(first: Option<String>, second: Option<String>) -> Option<String> {
    match (first, second) {
        (Some(a), Some(b)) => Some(format!("{a}, {b}")),
        (a, b) => a.or(b),
    }
}

fn strip_ending(text: &str, endings: &[String]) -> Option<String> {
    endings.iter().find_map(|ending| {
        let rest = text.strip_suffix(ending.as_str())?;
        let name = rest.trim_end();
        (rest.len() != name.len() && !name.is_empty()).then(|| name.to_owned())
    })
}

/// Separates "(…)" and everything after the first comma. A pack size such as "(200 g)" describes the
/// product, so it is returned on its own.
fn split_notes(text: &str) -> (String, Option<String>, Vec<String>) {
    let (mut name, mut size, mut notes) = (String::new(), None, Vec::new());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('(') {
        name.push_str(before);
        let (inside, after) = after.split_once(')').unwrap_or((after, ""));
        if inside.trim_start().starts_with(|c: char| c.is_ascii_digit()) {
            size = Some(normalize(inside));
        } else {
            notes.push(normalize(inside));
        }
        name.push(' ');
        rest = after;
    }
    name.push_str(rest);
    if let Some((before, after)) = name.split_once(',') {
        notes.push(normalize(after));
        name = before.to_owned();
    }
    notes.retain(|note| !note.is_empty());
    (name, size, notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        words: Words,
        ingredients: HashMap<String, i16>,
        products: HashMap<String, i16>,
        decisions: HashMap<String, Decision>,
    }

    impl Fixture {
        fn new() -> Self {
            let words = Words::load(std::path::Path::new("../catalog")).unwrap();
            let ingredients = (0..)
                .zip(&words.ingredients)
                .flat_map(|(id, ingredient)| ingredient.names.iter().map(move |name| (name.clone(), id)))
                .collect();
            Self {
                words,
                ingredients,
                products: HashMap::from([("kaldu contoh".into(), 900)]),
                decisions: HashMap::from([
                    ("ayam negeri".into(), Decision::Is(901)),
                    ("simpan di kulkas".into(), Decision::NotAnIngredient),
                ]),
            }
        }

        fn read(&self, text: &str, mapped: &[(i16, &str)]) -> Line {
            let reader = LineReader {
                words: &self.words,
                ingredients: &self.ingredients,
                products: &self.products,
                decisions: &self.decisions,
            };
            reader.read(text, mapped)
        }

        /// kind | name's identity | amount | unit | variant | preparation
        fn short(&self, text: &str) -> String {
            let line = self.read(text, &[]);
            let name =
                line.concept.map(|id| match usize::try_from(id).ok().and_then(|id| self.words.ingredients.get(id)) {
                    Some(ingredient) => ingredient.name.clone(),
                    None => id.to_string(),
                });
            let amount = line.quantity.map(|q| match q.high {
                Some(high) => format!("{}-{high}", q.low),
                None => q.low.to_string(),
            });
            [Some(line.kind.as_str().to_owned()), name, amount, line.unit, line.variant, line.preparation]
                .map(Option::unwrap_or_default)
                .join("|")
        }
    }

    #[test]
    fn reads_real_text_patterns() {
        let fixture = Fixture::new();
        for (text, expected) in [
            ("200 g daging ayam, potong-potong", "item|ayam|200|g||potong-potong"),
            ("200gr Ayam potong dadu", "item|ayam|200|g||potong dadu"),
            ("Ayam 200 g", "item|ayam|200|g||"),
            ("2 wortel", "item|wortel|2|buah||"),
            ("2-3 batang sereh, memarkan", "item|serai|2-3|batang||memarkan"),
            ("300 g ayam fillet, iris", "item|ayam|300|g|fillet|iris"),
            ("1 bungkus (200 g) Kaldu Contoh", "product|900|1|bungkus|200 g|"),
            ("2 ½ sdm minyak goreng", "item|minyak goreng|5/2|sdm||"),
            ("Garam secukupnya", "to_taste|garam||||"),
            ("garam dan merica secukupnya", "unresolved|||||"),
            ("Daun bawang untuk taburan", "to_taste|daun bawang||||untuk taburan"),
            ("Garnish:", "heading|||||"),
            ("Bumbu halus", "heading|||||"),
            ("100 ml krim kental atau susu evaporasi", "item||100|ml||"),
            ("500 g ayam negeri", "item|901|500|g||"),
            ("Simpan di kulkas", "heading|||||"),
            ("200 g bayam", "item|bayam|200|g||"),
            ("2 sdm kaldu ayam spesial", "unresolved|||||"),
            ("1 blok makanan ajaib", "unresolved|||||"),
        ] {
            assert_eq!(fixture.short(text), expected, "{text}");
        }
    }

    #[test]
    fn the_mapping_settles_a_line_only_when_one_entry_matches() {
        let fixture = Fixture::new();
        let one = fixture.read("2 sdm kaldu ayam spesial", &[(50, "kaldu ayam")]);
        assert_eq!((one.concept, one.variant.as_deref()), (Some(50), Some("spesial")));
        let two = fixture.read("2 sdm kaldu ayam spesial", &[(50, "kaldu ayam"), (1, "ayam")]);
        assert_eq!(two.kind, LineKind::Unresolved);
    }
}
