//! Catalogue search: which entries match the dialog's search box.

use jetty_config::{Category, Entry, entries};

/// Whether `e` matches `query`: a case-insensitive substring of its label,
/// hint or key. An empty query matches everything.
pub(crate) fn matches(e: &Entry, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    e.label.to_lowercase().contains(&q)
        || e.hint.is_some_and(|h| h.to_lowercase().contains(&q))
        || e.key.to_lowercase().contains(&q)
}

/// The matching entries grouped by category, in catalogue order. Categories
/// with no match are left out.
pub(crate) fn search(query: &str) -> Vec<(Category, Vec<&'static Entry>)> {
    Category::ALL
        .iter()
        .filter_map(|&c| {
            let found: Vec<&'static Entry> = entries()
                .iter()
                .filter(|e| e.category == c && matches(e, query))
                .collect();
            (!found.is_empty()).then_some((c, found))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_config::entry;

    fn found(query: &str, key: &str) -> bool {
        search(query)
            .iter()
            .flat_map(|(_, es)| es)
            .any(|e| e.key == key)
    }

    #[test]
    fn search_is_case_insensitive_over_label_hint_and_key() {
        assert!(found("LIGAT", "font.ligatures"));
        assert!(found("scrollback", "scrollback_lines"));
        let hint = entry("font.family").and_then(|e| e.hint).unwrap();
        assert!(found(hint, "font.family"));
        assert!(found(&hint.to_uppercase(), "font.family"));
    }

    #[test]
    fn search_groups_by_category_in_order() {
        let groups = search("");
        assert!(groups.len() >= 2);
        let order: Vec<usize> = groups
            .iter()
            .map(|(c, _)| Category::ALL.iter().position(|a| a == c).unwrap())
            .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]));
        let total: usize = groups.iter().map(|(_, es)| es.len()).sum();
        assert_eq!(total, entries().len());
        assert!(search("zzz").is_empty());
    }
}
