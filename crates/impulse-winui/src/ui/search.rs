//! Finding headphones by name.

use impulse_core::autoeq::HeadphoneEntry;

/// One pair of headphones, which several people may have measured.
pub struct Headphones {
    pub name: String,
    lower: String,
    /// The best one first.
    pub measured: Vec<HeadphoneEntry>,
}

pub fn group(entries: Vec<HeadphoneEntry>) -> Vec<Headphones> {
    let mut entries = entries;
    entries.sort_by(|a, b| (&a.name, a.rank, &a.source).cmp(&(&b.name, b.rank, &b.source)));
    let mut groups: Vec<Headphones> = Vec::new();
    for entry in entries {
        match groups.last_mut() {
            Some(last) if last.name == entry.name => last.measured.push(entry),
            _ => groups.push(Headphones {
                name: entry.name.clone(),
                lower: entry.name.to_lowercase(),
                measured: vec![entry],
            }),
        }
    }
    groups
}

/// The best matches first: at the start of the name, at the start of a word,
/// somewhere in it, and then all words somewhere.
pub fn search<'a>(all: &'a [Headphones], query: &str) -> Vec<&'a Headphones> {
    const MOST: usize = 30;
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut found: Vec<_> = all
        .iter()
        .filter_map(|h| {
            let how = if h.lower.starts_with(&query) {
                0
            } else if h.lower.split_whitespace().any(|w| w.starts_with(&query)) {
                1
            } else if h.lower.contains(&query) {
                2
            } else if words.iter().all(|w| h.lower.contains(w)) {
                3
            } else {
                return None;
            };
            Some((how, h.measured[0].rank, &h.lower, h))
        })
        .collect();
    found.sort_by_key(|(how, rank, lower, _)| (*how, *rank, *lower));
    found.into_iter().take(MOST).map(|f| f.3).collect()
}

/// The headphones with exactly this name.
pub fn named<'a>(all: &'a [Headphones], name: &str) -> Option<&'a Headphones> {
    let lower = name.trim().to_lowercase();
    all.iter().find(|h| h.lower == lower)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<Headphones> {
        let entry = |name: &str, source: &str, rank| HeadphoneEntry {
            source: source.into(),
            form: "over-ear".into(),
            name: name.into(),
            rank,
            has_ir: true,
        };
        group(vec![
            entry("Sennheiser HD 600", "crinacle", 1),
            entry("Sennheiser HD 600", "oratory1990", 0),
            entry("HD Something", "Rtings", 2),
            entry("HIFIMAN Edition XS", "oratory1990", 0),
            entry("OldHD", "Rtings", 2),
        ])
    }

    fn names(query: &str) -> Vec<String> {
        search(&all(), query)
            .iter()
            .map(|h| h.name.clone())
            .collect()
    }

    #[test]
    fn the_best_measurement_comes_first() {
        let all = all();
        assert_eq!(all.len(), 4);
        let sources = &named(&all, " sennheiser hd 600").unwrap().measured;
        assert_eq!(sources[0].source, "oratory1990");
        assert_eq!(sources[1].source, "crinacle");
        assert!(named(&all, "Sennheiser").is_none());
    }

    #[test]
    fn the_best_match_comes_first() {
        assert_eq!(names("hd"), ["HD Something", "Sennheiser HD 600", "OldHD"]);
        assert_eq!(names("600 senn"), ["Sennheiser HD 600"]);
        assert_eq!(names("edition xs"), ["HIFIMAN Edition XS"]);
        assert!(names("  ").is_empty() && names("nothing").is_empty());
    }
}
