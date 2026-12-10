//! The installed font families, as the settings dialog lists them.

/// The installed font families, as the settings dialog lists them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FontFamilies {
    /// The families with a monospaced face; a subset of `all`.
    pub monospace: Vec<String>,
    /// Every family.
    pub all: Vec<String>,
}

impl FontFamilies {
    /// The families of `faces`, each `(family name, monospaced)`: sorted case-insensitively,
    /// without duplicates. Hidden families (a name starting with `.`) are left out.
    pub(crate) fn from_faces<'a>(faces: impl IntoIterator<Item = (&'a str, bool)>) -> Self {
        let mut f = Self::default();
        for (name, monospaced) in faces {
            if name.is_empty() || name.starts_with('.') {
                continue;
            }
            f.all.push(name.to_owned());
            if monospaced {
                f.monospace.push(name.to_owned());
            }
        }
        for list in [&mut f.monospace, &mut f.all] {
            list.sort_by_cached_key(|n| (n.to_lowercase(), n.clone()));
            list.dedup();
        }
        f
    }
}
