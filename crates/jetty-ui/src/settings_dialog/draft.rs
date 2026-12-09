//! The dialog's draft: edits over a base `Settings`, none applied until Save.

use std::collections::BTreeMap;

use jetty_config::{Entry, SettingEdit, SettingValue, Settings, entries};

/// The index of `e` in the catalogue, which orders the edits.
fn index_of(e: &Entry) -> Option<usize> {
    entries().iter().position(|c| c.key == e.key)
}

/// Edits over a base `Settings`, keyed by catalogue index so they stay in
/// catalogue order.
pub(crate) struct Draft {
    base: Settings,
    edits: BTreeMap<usize, SettingValue>,
}

impl Draft {
    pub(crate) fn new(base: Settings) -> Self {
        Self {
            base,
            edits: BTreeMap::new(),
        }
    }

    pub(crate) fn base(&self) -> &Settings {
        &self.base
    }

    /// The draft value for `e` if there is one, else the base's.
    pub(crate) fn value(&self, e: &Entry) -> SettingValue {
        index_of(e)
            .and_then(|i| self.edits.get(&i))
            .cloned()
            .unwrap_or_else(|| e.read(&self.base))
    }

    /// Sets `e` to `v`. The base's own value removes the edit.
    pub(crate) fn set(&mut self, e: &'static Entry, v: SettingValue) {
        let Some(i) = index_of(e) else { return };
        if v == e.read(&self.base) {
            self.edits.remove(&i);
        } else {
            self.edits.insert(i, v);
        }
    }

    pub(crate) fn is_changed(&self, e: &Entry) -> bool {
        index_of(e).is_some_and(|i| self.edits.contains_key(&i))
    }

    // Save and the discard prompt use it in the next change.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn is_dirty(&self) -> bool {
        !self.edits.is_empty()
    }

    /// Adopts a new base (the file changed), keeping the edits. An edit the
    /// new base already holds is dropped.
    pub(crate) fn rebase(&mut self, base: Settings) {
        self.edits
            .retain(|&i, v| entries().get(i).is_some_and(|e| *v != e.read(&base)));
        self.base = base;
    }

    /// The base plus the edits whose entry previews.
    pub(crate) fn preview(&self) -> Settings {
        let mut s = self.base.clone();
        for (&i, v) in &self.edits {
            if let Some(e) = entries().get(i).filter(|e| e.previews) {
                e.write(&mut s, v);
            }
        }
        s
    }

    /// Every edit, in catalogue order.
    // Save uses it in the next change.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn edits(&self) -> Vec<SettingEdit> {
        self.edits
            .iter()
            .filter_map(|(&i, v)| entries().get(i).map(|e| e.edit(v)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_config::entry;

    fn e(key: &str) -> &'static Entry {
        entry(key).unwrap()
    }

    fn s(v: &str) -> SettingValue {
        SettingValue::Str(v.into())
    }

    fn with(key: &str, v: &SettingValue) -> Settings {
        let mut b = Settings::default();
        e(key).write(&mut b, v);
        b
    }

    #[test]
    fn setting_the_base_value_removes_the_edit() {
        let mut d = Draft::new(Settings::default());
        let tabs = e("tabs.style");
        assert_eq!(d.value(tabs), s("wrap"));
        d.set(tabs, s("scroll"));
        assert!(d.is_dirty() && d.is_changed(tabs));
        d.set(tabs, s("wrap"));
        assert!(!d.is_dirty() && !d.is_changed(tabs));
        assert_eq!(d.edits().len(), 0);
    }

    #[test]
    fn rebase_keeps_edits_and_adopts_the_rest() {
        let mut d = Draft::new(Settings::default());
        d.set(e("font.size_px"), SettingValue::Float(18.0));
        let mut base = with("tabs.style", &s("scroll"));
        e("font.size_px").write(&mut base, &SettingValue::Float(16.0));
        d.rebase(base);
        assert_eq!(d.value(e("font.size_px")), SettingValue::Float(18.0));
        assert_eq!(d.value(e("tabs.style")), s("scroll"));
        let edits = d.edits();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].key, "font.size_px");
    }

    #[test]
    fn rebase_drops_an_edit_the_new_base_already_has() {
        let mut d = Draft::new(Settings::default());
        d.set(e("font.size_px"), SettingValue::Float(18.0));
        d.rebase(with("font.size_px", &SettingValue::Float(18.0)));
        assert!(!d.is_dirty());
    }

    #[test]
    fn preview_leaves_out_non_previewing_entries() {
        let mut d = Draft::new(Settings::default());
        assert!(e("colors.scheme").previews && !e("new_terminal").previews);
        d.set(e("colors.scheme"), s("gruvbox-dark"));
        d.set(e("new_terminal"), s("window"));
        let p = d.preview();
        assert_eq!(p.colors.name(), "gruvbox-dark");
        assert_eq!(p.new_terminal, d.base().new_terminal);
        assert_ne!(
            e("new_terminal").read(&p),
            s("window"),
            "default must differ from the edit for this test to mean anything"
        );
    }

    #[test]
    fn edits_are_in_catalogue_order() {
        let mut d = Draft::new(Settings::default());
        d.set(e("tabs.style"), s("scroll"));
        d.set(e("font.size_px"), SettingValue::Float(18.0));
        d.set(e("colors.scheme"), s("gruvbox-dark"));
        let keys: Vec<&str> = d.edits().iter().map(|x| x.key).collect();
        let order: Vec<usize> = keys
            .iter()
            .map(|k| entries().iter().position(|c| c.key == *k).unwrap())
            .collect();
        assert_eq!(keys.len(), 3);
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{keys:?}");
    }
}
