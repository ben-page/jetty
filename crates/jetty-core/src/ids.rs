//! Typed identifiers and their generator.

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(u64);

        impl $name {
            /// The raw value, for adapters (wire, logs) that need a plain integer.
            #[must_use]
            pub fn get(self) -> u64 {
                self.0
            }
        }

        impl From<u64> for $name {
            fn from(raw: u64) -> Self {
                Self(raw)
            }
        }
    };
}

id_type!(
    /// Identifies a window.
    WindowId
);
id_type!(
    /// Identifies a workspace.
    WorkspaceId
);
id_type!(
    /// Identifies a tab.
    TabId
);
id_type!(
    /// Identifies a terminal.
    TerminalId
);
id_type!(
    /// Identifies a session.
    SessionId
);

/// Generates ids, starting at 1. One generator is shared by all id types;
/// ids are never reused.
#[derive(Debug)]
pub struct IdGen {
    next: u64,
}

impl IdGen {
    /// Creates a generator whose first id is 1.
    #[must_use]
    pub fn new() -> Self {
        Self { next: 1 }
    }

    /// Creates a generator whose first id is `last + 1`, so ids loaded from
    /// storage (up to `last`) are never reissued.
    #[must_use]
    pub fn starting_after(last: u64) -> Self {
        Self {
            next: last.saturating_add(1),
        }
    }

    /// Returns the next id as the requested type.
    #[allow(clippy::should_implement_trait)] // not an Iterator: generic over the id type
    pub fn next<T: From<u64>>(&mut self) -> T {
        let id = self.next;
        self.next += 1;
        T::from(id)
    }
}

impl Default for IdGen {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_increasing() {
        let mut g = IdGen::new();
        let a: TerminalId = g.next();
        let b: TerminalId = g.next();
        let c: TerminalId = g.next();
        assert_eq!([a.get(), b.get(), c.get()], [1, 2, 3]);
        assert!(a < b && b < c);
    }

    #[test]
    fn starting_after_skips_loaded_ids() {
        let mut g = IdGen::starting_after(10);
        let s: SessionId = g.next();
        assert_eq!(s.get(), 11);
        assert_eq!(IdGen::starting_after(0).next::<TabId>().get(), 1);
    }

    #[test]
    fn distinct_id_types_do_not_mix() {
        fn window(id: WindowId) -> u64 {
            id.get()
        }
        fn tab(id: TabId) -> u64 {
            id.get()
        }
        let mut g = IdGen::new();
        let w: WindowId = g.next();
        let t: TabId = g.next();
        assert_ne!(window(w), tab(t));
    }
}
