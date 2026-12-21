//! Exact amounts. They are fractions from the recipe to the database, and are rounded only for display.

use num_rational::Ratio;
use num_traits::{CheckedMul, Zero};
use serde::{Deserialize, Serialize};

pub type Amount = Ratio<i64>;

/// One amount, or a range such as "2-3".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quantity {
    #[serde(with = "as_text")]
    pub low: Amount,
    #[serde(with = "as_text::optional", default, skip_serializing_if = "Option::is_none")]
    pub high: Option<Amount>,
}

impl Quantity {
    pub fn exact(amount: Amount) -> Self {
        Self { low: amount, high: None }
    }

    pub fn scale(self, by: Amount) -> Option<Self> {
        Some(Self {
            low: self.low.checked_mul(&by)?,
            high: match self.high {
                Some(high) => Some(high.checked_mul(&by)?),
                None => None,
            },
        })
    }

    /// A range plus an exact amount stays a range.
    pub fn plus(self, other: Self) -> Self {
        let high = (self.high.is_some() || other.high.is_some())
            .then(|| self.high.unwrap_or(self.low) + other.high.unwrap_or(other.low));
        Self { low: self.low + other.low, high }
    }

    pub fn top(self) -> Amount {
        self.high.unwrap_or(self.low)
    }
}

const SYMBOLS: [(char, i64, i64); 9] = [
    ('½', 1, 2),
    ('¼', 1, 4),
    ('¾', 3, 4),
    ('⅓', 1, 3),
    ('⅔', 2, 3),
    ('⅛', 1, 8),
    ('⅜', 3, 8),
    ('⅝', 5, 8),
    ('⅞', 7, 8),
];

/// Reads an amount or a range at the start of the text, and returns it with the rest of the text.
pub fn read(text: &str) -> Option<(Quantity, &str)> {
    let (low, rest) = read_one(text)?;
    let after = rest.trim_start();
    for separator in ["-", "–", "—", "s/d ", "sampai "] {
        if let Some(next) = after.strip_prefix(separator)
            && let Some((high, rest)) = read_one(next.trim_start())
            && high > low
        {
            return Some((Quantity { low, high: Some(high) }, rest));
        }
    }
    Some((Quantity::exact(low), rest))
}

fn read_one(text: &str) -> Option<(Amount, &str)> {
    if let Some(found) = symbol(text) {
        return Some(found);
    }
    let (whole, rest) = digits(text)?;
    if let Some(under) = rest.strip_prefix('/') {
        let (under, rest) = digits(under)?;
        return (under != 0 && whole != 0).then(|| (Amount::new(whole, under), rest));
    }
    if let Some(decimals) = rest.strip_prefix([',', '.'])
        && let Some((value, after)) = digits(decimals)
    {
        let length = decimals.len() - after.len();
        // "1.000" is one thousand in Indonesian text; "1,5" and "1.5" are one and a half.
        if rest.starts_with('.') && length == 3 && whole != 0 {
            return Some((Amount::from(whole.checked_mul(1000)? + value), after));
        }
        let under = 10_i64.checked_pow(u32::try_from(length).ok()?)?;
        let amount = Amount::from(whole) + Amount::new(value, under);
        return (!amount.is_zero()).then_some((amount, after));
    }
    // "1 1/2", "1 ½" and "1½"
    let next = rest.trim_start();
    if let Some((part, after)) = symbol(next) {
        return Some((Amount::from(whole) + part, after));
    }
    if let Some((top, after)) = digits(next)
        && let Some((under, after)) = after.strip_prefix('/').and_then(digits)
        && top < under
    {
        return Some((Amount::from(whole) + Amount::new(top, under), after));
    }
    (whole != 0).then_some((Amount::from(whole), rest))
}

fn symbol(text: &str) -> Option<(Amount, &str)> {
    let first = text.chars().next()?;
    let (_, top, under) = SYMBOLS.iter().find(|(symbol, ..)| *symbol == first)?;
    Some((Amount::new(*top, *under), &text[first.len_utf8()..]))
}

fn digits(text: &str) -> Option<(i64, &str)> {
    let end = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    // Longer numbers are not kitchen amounts, and short ones cannot overflow when scaled.
    if end > 7 {
        return None;
    }
    Some((text[..end].parse().ok()?, &text[end..]))
}

/// A whole number, or a fraction such as "3/2".
pub fn to_text(amount: Amount) -> String {
    amount.to_string()
}

/// Rounds to what a cook can measure. Never shows a real amount as zero.
pub fn display(amount: Amount, by_measure: bool) -> String {
    if by_measure && amount >= Amount::from(10) {
        return amount.round().to_integer().to_string();
    }
    const PARTS: [(i64, i64, &str); 7] =
        [(0, 1, ""), (1, 4, "¼"), (1, 3, "⅓"), (1, 2, "½"), (2, 3, "⅔"), (3, 4, "¾"), (1, 1, "")];
    let mut whole = amount.trunc().to_integer();
    let part = amount.fract();
    let distance = |top: i64, under: i64| {
        let gap = part - Amount::new(top, under);
        if gap < Amount::zero() { -gap } else { gap }
    };
    let (top, under, symbol) =
        PARTS.into_iter().min_by_key(|(top, under, _)| distance(*top, *under)).unwrap_or(PARTS[0]);
    if top == under {
        whole += 1;
    }
    match (whole, symbol) {
        (0, "") if amount.is_zero() => "0".into(),
        (0, "") => "¼".into(),
        (0, symbol) => symbol.into(),
        (whole, "") => whole.to_string(),
        (whole, symbol) => format!("{whole} {symbol}"),
    }
}

/// Amounts travel as text, so fractions stay exact.
pub mod as_text {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    use super::Amount;

    pub fn serialize<S: Serializer>(amount: &Amount, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(amount)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Amount, D::Error> {
        String::deserialize(d)?.parse().map_err(D::Error::custom)
    }

    pub mod optional {
        use super::{Amount, Deserialize, Deserializer, Error, Serializer};

        pub fn serialize<S: Serializer>(amount: &Option<Amount>, s: S) -> Result<S::Ok, S::Error> {
            match amount {
                Some(amount) => s.collect_str(amount),
                None => s.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Amount>, D::Error> {
            Option::<String>::deserialize(d)?.map(|text| text.parse().map_err(D::Error::custom)).transpose()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn amount(text: &str) -> String {
        let (quantity, rest) = read(text).unwrap();
        let high = quantity.high.map(|high| format!("-{high}")).unwrap_or_default();
        format!("{}{high}|{}", quantity.low, rest.trim())
    }

    #[test]
    fn reads_the_ways_recipes_write_amounts() {
        for (text, expected) in [
            ("200 g ayam", "200|g ayam"),
            ("200g ayam", "200|g ayam"),
            ("1/2 sdt", "1/2|sdt"),
            ("½ sdt", "1/2|sdt"),
            ("1 1/2 sdm", "3/2|sdm"),
            ("1½ sdm", "3/2|sdm"),
            ("2 ¾ sdm", "11/4|sdm"),
            ("1,5 kg", "3/2|kg"),
            ("1.5 kg", "3/2|kg"),
            ("1.000 ml", "1000|ml"),
            ("2-3 buah", "2-3|buah"),
            ("2 – 3 buah", "2-3|buah"),
        ] {
            assert_eq!(amount(text), expected, "{text}");
        }
        for text in ["garam", "0 g", "1/0 g", "", "99999999999 g"] {
            assert!(read(text).is_none(), "{text}");
        }
    }

    #[test]
    fn scaling_is_exact_and_reversible() {
        let third = Quantity::exact(Amount::new(1, 3));
        let scaled = third.scale(Amount::new(7, 4)).unwrap();
        assert_eq!(scaled.scale(Amount::new(4, 7)).unwrap(), third);
        let range = Quantity { low: 2.into(), high: Some(3.into()) };
        assert_eq!(range.scale(2.into()).unwrap(), Quantity { low: 4.into(), high: Some(6.into()) });
        assert_eq!(range.plus(third).high, Some(Amount::new(10, 3)));
        assert!(Quantity::exact(i64::MAX.into()).scale(2.into()).is_none());
    }

    #[test]
    fn display_never_hides_an_amount() {
        assert_eq!(display(Amount::new(1, 50), false), "¼");
        assert_eq!(display(Amount::new(1, 3), false), "⅓");
        assert_eq!(display(Amount::new(7, 2), false), "3 ½");
        assert_eq!(display(Amount::new(39, 10), false), "4");
        assert_eq!(display(Amount::new(400, 3), true), "133");
    }
}
