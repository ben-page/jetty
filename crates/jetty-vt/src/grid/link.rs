//! OSC 8 hyperlinks and the interning table that gives each distinct link a terminal-wide id.
//!
//! A link lives in the interned [`Style`](super::Style), so cells carry it through their style id with no storage of
//! their own. The table is collected with the styles: a link is live while a live style refers to it.

use std::collections::BTreeMap;

/// A link's id, unique within one terminal. It is 32 bits wide, so no realistic stream exhausts it. The ids of links
/// no style refers to are reused after a collection; ask [`Terminal::link_at`](crate::Terminal::link_at) for a
/// link's URI and never keep a `LinkId` across feeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LinkId(pub(crate) u32);

/// A link as the program gave it: the `id=` parameter, if any, and the URI. Equal links share one entry.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Link {
    id: Option<Box<[u8]>>,
    uri: Box<str>,
}

impl Link {
    /// The URI.
    pub(crate) fn uri(&self) -> &str {
        &self.uri
    }

    /// Whether the program gave the link an `id`, which joins its runs anywhere on the screen.
    pub(crate) fn has_id(&self) -> bool {
        self.id.is_some()
    }

    /// The bytes the table charges for this entry: the slot and its index key (two copies of the text) and a fixed
    /// share for the map node.
    fn cost(&self) -> usize {
        const ENTRY_OVERHEAD: usize = 64;
        let text = self.uri.len() + self.id.as_ref().map_or(0, |id| id.len());
        ENTRY_OVERHEAD + 2 * text
    }
}

/// The bytes a table may hold before it first collects, and the smallest budget a collection sets for the next one.
const COLLECT_FLOOR_BYTES: usize = 4 << 20;

/// The links of one terminal, interned: equal links (same id and URI) share an id.
///
/// The table has no fixed capacity. A collection (see [`Links::collect`]) frees the links no style refers to, and
/// their ids are reused afterwards. Because a URI can be 4 KiB, the table asks for a collection by the bytes it
/// holds, not only by the count of styles.
#[derive(Debug)]
pub(crate) struct Links {
    slots: Vec<Option<Link>>,
    index: BTreeMap<Link, LinkId>,
    /// Unused ids below `slots.len()`, descending, so `pop` yields the lowest.
    free: Vec<u32>,
    /// What the held links cost, by [`Link::cost`].
    held: usize,
    collect_at: usize,
    /// One bit per slot; reused by every collection.
    marks: Vec<u64>,
}

impl Links {
    /// An empty table.
    pub(crate) fn new() -> Self {
        Self {
            slots: Vec::new(),
            index: BTreeMap::new(),
            free: Vec::new(),
            held: 0,
            collect_at: COLLECT_FLOOR_BYTES,
            marks: Vec::new(),
        }
    }

    /// The id of the link `id` and `uri` name: its existing id, else the lowest free id, else a new one. `None`
    /// only when every 32-bit id is in use.
    pub(crate) fn intern(&mut self, id: Option<&[u8]>, uri: &str) -> Option<LinkId> {
        let link = Link {
            id: id.map(Box::from),
            uri: Box::from(uri),
        };
        if let Some(&found) = self.index.get(&link) {
            return Some(found);
        }
        let slot = if let Some(slot) = self.free.pop() {
            slot
        } else {
            let next = u32::try_from(self.slots.len()).ok()?;
            self.slots.push(None);
            next
        };
        self.held += link.cost();
        self.slots[slot as usize] = Some(link.clone());
        let found = LinkId(slot);
        self.index.insert(link, found);
        Some(found)
    }

    /// The link with this id; `None` for an unknown or freed id.
    pub(crate) fn get(&self, id: LinkId) -> Option<&Link> {
        self.slots.get(usize::try_from(id.0).ok()?)?.as_ref()
    }

    /// How many links the table holds.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.index.len()
    }

    /// Whether the table holds more than twice the bytes it held after the last collection (and past the floor).
    pub(crate) fn wants_collect(&self) -> bool {
        self.held > self.collect_at
    }

    /// Frees every link except those `live` yields; ids past the table are ignored.
    ///
    /// Freed ids are reused by later interning. The next collection is due at twice the bytes still held, never
    /// below [`COLLECT_FLOOR_BYTES`].
    pub(crate) fn collect(&mut self, live: impl IntoIterator<Item = LinkId>) {
        let slots = self.slots.len();
        self.marks.clear();
        self.marks.resize(slots.div_ceil(64), 0);
        for id in live {
            match usize::try_from(id.0) {
                Ok(id) if id < slots => self.marks[id / 64] |= 1 << (id % 64),
                _ => {}
            }
        }
        let marked = |marks: &[u64], id: usize| marks[id / 64] & (1 << (id % 64)) != 0;
        for id in 0..slots {
            if marked(&self.marks, id) {
                continue;
            }
            if let Some(link) = self.slots[id].take() {
                self.held -= link.cost();
                self.index.remove(&link);
            }
        }
        let used = (0..slots)
            .rev()
            .find(|&id| marked(&self.marks, id))
            .map_or(0, |id| id + 1);
        self.slots.truncate(used);
        let mut free = std::mem::take(&mut self.free);
        free.clear();
        free.extend(
            (0..used)
                .rev()
                .filter(|&id| !marked(&self.marks, id))
                .filter_map(|id| u32::try_from(id).ok()),
        );
        self.free = free;
        if self.slots.capacity() > 4 * self.slots.len().max(16) {
            self.slots.shrink_to_fit();
        }
        self.collect_at = COLLECT_FLOOR_BYTES.max(2 * self.held);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_links_share_an_id() {
        let mut links = Links::new();
        let a = links.intern(Some(b"x"), "u");
        assert_eq!(links.intern(Some(b"x"), "u"), a);
        assert_ne!(links.intern(None, "u"), a, "no id is another link");
        assert_ne!(
            links.intern(Some(b"y"), "u"),
            a,
            "another id is another link"
        );
        assert_ne!(
            links.intern(Some(b"x"), "v"),
            a,
            "another URI is another link"
        );
        assert_eq!(links.len(), 4);
        let found = a.and_then(|a| links.get(a)).map(|l| (l.uri(), l.has_id()));
        assert_eq!(found, Some(("u", true)));
    }

    #[test]
    fn collect_frees_unreferenced_links_and_reuses_their_ids() {
        let mut links = Links::new();
        let ids: Vec<LinkId> = (0..4)
            .filter_map(|n| links.intern(None, &format!("u{n}")))
            .collect();
        links.collect([ids[2]]);
        assert_eq!(links.len(), 1);
        assert!(links.get(ids[0]).is_none());
        assert_eq!(links.get(ids[2]).map(Link::uri), Some("u2"));
        assert_eq!(
            links.intern(None, "w"),
            Some(LinkId(0)),
            "lowest free id first"
        );
        assert_eq!(
            links.intern(None, "u0"),
            Some(LinkId(1)),
            "a freed link interns again"
        );
        assert_eq!(links.intern(None, "z"), Some(LinkId(3)));
    }

    #[test]
    fn collect_ignores_ids_past_the_table() {
        let mut links = Links::new();
        let a = links.intern(None, "u");
        links.collect(a.into_iter().chain([LinkId(900)]));
        assert_eq!(links.len(), 1);
    }

    #[test]
    fn long_uris_ask_for_a_collection_by_bytes() {
        let mut links = Links::new();
        let long = "u".repeat(4096);
        let mut n = 0;
        while !links.wants_collect() {
            links.intern(None, &format!("{long}{n}"));
            n += 1;
        }
        assert!(
            n < 1_000,
            "{n} links of 4 KiB before a collection: the byte budget did not apply"
        );
        links.collect([]);
        assert_eq!(links.len(), 0);
        assert!(!links.wants_collect());
    }
}
