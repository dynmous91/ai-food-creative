//! Finds approved names that are spelled almost like a text.

use std::collections::{HashMap, HashSet};

/// The closest names, one for each identity, best first.
pub fn nearest<'a>(text: &str, names: impl Iterator<Item = (&'a str, i16)>, limit: usize) -> Vec<(&'a str, i16)> {
    let own = triples(text);
    let mut best: HashMap<i16, (f32, &str)> = HashMap::new();
    for (name, id) in names {
        let other = triples(name);
        let shared = own.intersection(&other).count() as f32;
        // How much of the name appears in the text matters most: the text often has extra words.
        let score = 0.7 * shared / other.len().max(1) as f32 + 0.3 * shared / own.len().max(1) as f32;
        let entry = best.entry(id).or_insert((score, name));
        if score > entry.0 {
            *entry = (score, name);
        }
    }
    let mut ranked: Vec<_> = best.into_iter().filter(|(_, (score, _))| *score > 0.15).collect();
    ranked.sort_by(|a, b| b.1.0.total_cmp(&a.1.0).then(a.0.cmp(&b.0)));
    ranked.into_iter().take(limit).map(|(id, (_, name))| (name, id)).collect()
}

fn triples(text: &str) -> HashSet<String> {
    let mut found = HashSet::new();
    for word in text.split_whitespace() {
        let letters: Vec<char> = format!("  {} ", word.to_lowercase()).chars().collect();
        found.extend(letters.windows(3).map(|three| three.iter().collect::<String>()));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn misspelled_names_find_the_right_one() {
        let names = [("bawang putih", 1), ("bawang merah", 2), ("ayam", 3), ("bayam", 4)];
        assert_eq!(nearest("bawang putihh tunggal", names.into_iter(), 5)[0].1, 1);
        assert_eq!(nearest("ayam negeri", names.into_iter(), 5)[0].1, 3);
        assert!(nearest("xyz", names.into_iter(), 5).is_empty());
    }
}
