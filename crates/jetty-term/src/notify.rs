//! The notification policy: OSC 9 (iTerm2), OSC 777 (urxvt `notify`) and OSC 99 (kitty, the
//! title/body subset) as the engine delivers them, turned into [`TerminalNotification`]s.
//!
//! Text that is not valid UTF-8 is replaced lossily; [`TerminalNotification::new`] then strips
//! control characters and caps it.

use std::borrow::Cow;

use jetty_core::{
    MAX_NOTIFY_BODY, MAX_NOTIFY_TITLE, NotifySource, Occasion, TerminalNotification, Urgency,
};

use crate::decode::base64_decode;

/// The most OSC 99 ids with chunks pending per terminal; opening another drops the oldest.
const MAX_PENDING: usize = 4;
/// The longest OSC 99 id.
const MAX_OSC99_ID_BYTES: usize = 64;

/// An OSC 9 notification with `body`. The engine has already split off `ConEmu` commands.
pub(crate) fn osc9(body: &[u8]) -> Option<TerminalNotification> {
    TerminalNotification::new(NotifySource::Osc9, None, &lossy(body), None, None)
}

/// An OSC 777 `notify` notification.
pub(crate) fn osc777(title: &[u8], body: &[u8]) -> Option<TerminalNotification> {
    TerminalNotification::new(
        NotifySource::Osc777,
        Some(&lossy(title)),
        &lossy(body),
        None,
        None,
    )
}

/// Which part of a notification an OSC 99 chunk carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Title,
    Body,
    /// A payload type that belongs to a notification but adds no text (`icon`, `buttons`); its
    /// other keys still apply.
    Unused,
}

/// One OSC 99 chunk's metadata.
#[derive(Debug)]
struct Osc99Chunk<'a> {
    id: &'a [u8],
    done: bool,
    part: Part,
    base64: bool,
    /// The raw `u` value, when the chunk set one.
    urgency: Option<&'a [u8]>,
    /// The raw `o` value, when the chunk set one.
    occasion: Option<&'a [u8]>,
}

impl<'a> Osc99Chunk<'a> {
    /// Parses `k=v:k=v`; `None` when the chunk is a control (`close`, `alive`, `?`) or unknown
    /// payload type, or its id is too long.
    fn parse(meta: &'a [u8]) -> Option<Self> {
        let mut chunk = Osc99Chunk {
            id: b"",
            done: true,
            part: Part::Title,
            base64: false,
            urgency: None,
            occasion: None,
        };
        for pair in meta.split(|&b| b == b':').filter(|p| !p.is_empty()) {
            let Some(eq) = pair.iter().position(|&b| b == b'=') else {
                continue;
            };
            let (key, value) = (&pair[..eq], &pair[eq + 1..]);
            match key {
                b"i" => chunk.id = value,
                b"d" => chunk.done = value != b"0",
                b"p" => {
                    chunk.part = match value {
                        b"title" => Part::Title,
                        b"body" => Part::Body,
                        b"icon" | b"buttons" => Part::Unused,
                        _ => return None,
                    }
                }
                b"e" => chunk.base64 = value == b"1",
                b"u" => chunk.urgency = Some(value),
                b"o" => chunk.occasion = Some(value),
                _ => {}
            }
        }
        (chunk.id.len() <= MAX_OSC99_ID_BYTES).then_some(chunk)
    }
}

/// An OSC 99 id whose chunks are still arriving. Text is kept sanitised and capped, so chunks
/// cannot grow memory past the final event's size.
#[derive(Debug, Default)]
struct Pending {
    id: Vec<u8>,
    title: String,
    title_chars: usize,
    body: String,
    body_chars: usize,
    urgency: Option<Urgency>,
    occasion: Option<Occasion>,
}

impl Pending {
    fn new(id: &[u8]) -> Self {
        Self {
            id: id.to_vec(),
            ..Self::default()
        }
    }

    fn add(&mut self, chunk: &Osc99Chunk<'_>, text: &str) {
        match chunk.part {
            Part::Title => append(
                &mut self.title,
                &mut self.title_chars,
                text,
                MAX_NOTIFY_TITLE,
            ),
            Part::Body => append(&mut self.body, &mut self.body_chars, text, MAX_NOTIFY_BODY),
            Part::Unused => {}
        }
        // The last value given wins, an unknown one included.
        if let Some(u) = chunk.urgency {
            self.urgency = parse_urgency(u);
        }
        if let Some(o) = chunk.occasion {
            self.occasion = parse_occasion(o);
        }
    }

    /// The most decoded bytes a chunk of `part` can still contribute: four per character that
    /// fits (the longest UTF-8 form).
    fn room(&self, part: Part) -> usize {
        let chars = match part {
            Part::Title => MAX_NOTIFY_TITLE - self.title_chars,
            Part::Body => MAX_NOTIFY_BODY - self.body_chars,
            Part::Unused => 0,
        };
        chars * 4
    }

    fn finish(self) -> Option<TerminalNotification> {
        TerminalNotification::new(
            NotifySource::Osc99,
            Some(&self.title),
            &self.body,
            self.urgency,
            self.occasion,
        )
    }
}

fn parse_urgency(v: &[u8]) -> Option<Urgency> {
    match v {
        b"0" => Some(Urgency::Low),
        b"1" => Some(Urgency::Normal),
        b"2" => Some(Urgency::Critical),
        _ => None,
    }
}

fn parse_occasion(v: &[u8]) -> Option<Occasion> {
    match v {
        b"always" => Some(Occasion::Always),
        b"unfocused" => Some(Occasion::Unfocused),
        b"invisible" => Some(Occasion::Invisible),
        _ => None,
    }
}

/// Appends `text` without control characters to `out`, keeping at most `max` characters.
fn append(out: &mut String, chars: &mut usize, text: &str, max: usize) {
    for c in text.chars().filter(|c| !c.is_control()) {
        if *chars >= max {
            break;
        }
        out.push(c);
        *chars += 1;
    }
}

/// OSC 99 chunk assembly for one terminal.
#[derive(Debug, Default)]
pub(crate) struct Osc99 {
    /// Oldest-opened first; at most [`MAX_PENDING`].
    pending: Vec<Pending>,
}

impl Osc99 {
    /// Takes one chunk's `key=value` metadata and its payload; returns the notification once an
    /// id's last chunk (`d=1`, the default) arrives. An `icon` or `buttons` chunk adds no text, but
    /// its `d`, `u` and `o` apply, so a final one delivers the notification. Controls (`close`,
    /// `alive`, `?` queries) and unknown payload types are ignored and never answered.
    pub(crate) fn feed(&mut self, metadata: &[u8], data: &[u8]) -> Option<TerminalNotification> {
        let chunk = Osc99Chunk::parse(metadata)?;
        let at = self.pending.iter().position(|p| p.id == chunk.id);
        let room = at.and_then(|i| self.pending.get(i)).map_or_else(
            || Pending::default().room(chunk.part),
            |p| p.room(chunk.part),
        );
        let decoded;
        let data = if chunk.base64 {
            // Cut to whole quads that decode to at least `room` bytes (at most two more), so a
            // character that fits is never split; the character cap then trims the rest.
            let keep = (room.div_ceil(3) * 4).min(data.len());
            decoded = base64_decode(&data[..keep])?;
            &decoded[..]
        } else {
            data
        };
        let text = lossy(data);
        if !chunk.done {
            if let Some(p) = at.and_then(|i| self.pending.get_mut(i)) {
                p.add(&chunk, &text);
            } else {
                if self.pending.len() == MAX_PENDING {
                    self.pending.remove(0);
                }
                let mut p = Pending::new(chunk.id);
                p.add(&chunk, &text);
                self.pending.push(p);
            }
            return None;
        }
        // A last chunk with no pending id is a whole notification; it evicts nothing.
        let mut p = at.map_or_else(|| Pending::new(chunk.id), |i| self.pending.remove(i));
        p.add(&chunk, &text);
        p.finish()
    }
}

fn lossy(b: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_text_is_capped_while_accumulating() {
        let mut osc99 = Osc99::default();
        let body = "y".repeat(1000);
        let title = "t".repeat(1000);
        for _ in 0..10 {
            assert_eq!(osc99.feed(b"i=a:d=0:p=body", body.as_bytes()), None);
            assert_eq!(osc99.feed(b"i=a:d=0", title.as_bytes()), None);
        }
        let p = &osc99.pending[0];
        assert_eq!(p.body.chars().count(), MAX_NOTIFY_BODY);
        assert_eq!(p.title.chars().count(), MAX_NOTIFY_TITLE);
    }

    fn text_of(n: Option<TerminalNotification>) -> (String, String) {
        let n = n.expect("a notification");
        (n.title.unwrap_or_default(), n.body)
    }

    #[test]
    fn a_final_chunk_of_an_ignored_type_delivers_the_notification() {
        let mut osc99 = Osc99::default();
        assert_eq!(osc99.feed(b"i=a:d=0:p=title", b"T"), None);
        assert_eq!(osc99.feed(b"i=a:d=0:p=body", b"B"), None);
        let got = osc99.feed(b"i=a:p=buttons:u=2:o=always", b"OK");
        let n = got.expect("delivered");
        assert_eq!(n.urgency, Some(Urgency::Critical));
        assert_eq!(n.occasion, Some(Occasion::Always));
        assert_eq!((n.title.as_deref(), n.body.as_str()), (Some("T"), "B"));
        assert!(osc99.pending.is_empty());
        // The ignored chunk adds no text, even when it is the final one.
        osc99.feed(b"i=b:d=0", b"T");
        let n = osc99.feed(b"i=b:p=icon", b"BODY").expect("delivered");
        assert_eq!((n.title.as_deref(), n.body.as_str()), (Some("T"), ""));
    }

    #[test]
    fn an_ignored_chunk_alone_delivers_nothing() {
        let mut osc99 = Osc99::default();
        assert_eq!(osc99.feed(b"p=icon", b"x"), None);
        assert_eq!(osc99.feed(b"i=a:p=icon:u=2", b"x"), None);
        assert!(osc99.pending.is_empty());
    }

    #[test]
    fn a_non_final_ignored_chunk_with_a_new_id_opens_a_pending_entry() {
        let mut osc99 = Osc99::default();
        for id in 1..=MAX_PENDING {
            assert_eq!(osc99.feed(format!("i={id}:d=0").as_bytes(), b"T"), None);
        }
        // It adds no text, but it opens an entry for its id like any other chunk, and so evicts
        // the oldest.
        assert_eq!(osc99.feed(b"i=n:d=0:p=icon:u=2", b"x"), None);
        let ids: Vec<&[u8]> = osc99.pending.iter().map(|p| p.id.as_slice()).collect();
        assert_eq!(ids, [&b"2"[..], b"3", b"4", b"n"]);
        let p = &osc99.pending[MAX_PENDING - 1];
        assert_eq!((p.title.as_str(), p.body.as_str()), ("", ""));
        assert_eq!(p.urgency, Some(Urgency::Critical));
        // A later chunk of the id finishes it with the icon chunk's keys.
        let n = osc99.feed(b"i=n", b"Hi").expect("delivered");
        assert_eq!(
            (n.title.as_deref(), n.urgency),
            (Some("Hi"), Some(Urgency::Critical))
        );
    }

    #[test]
    fn control_payload_types_neither_deliver_nor_complete() {
        let mut osc99 = Osc99::default();
        osc99.feed(b"i=a:d=0", b"T");
        for p in [&b"close"[..], b"alive", b"?"] {
            let mut meta = b"i=a:u=2:p=".to_vec();
            meta.extend_from_slice(p);
            assert_eq!(osc99.feed(&meta, b"x"), None);
        }
        let n = osc99.feed(b"i=a:p=body", b"B").expect("still pending");
        assert_eq!((n.title.as_deref(), n.body.as_str()), (Some("T"), "B"));
        assert_eq!(n.urgency, None);
    }

    #[test]
    fn an_oversize_base64_payload_is_cut_before_decoding() {
        use base64::Engine as _;
        let encode = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        let mut osc99 = Osc99::default();
        let big = encode(&"x".repeat(768 * 1024));
        let (_, body) = text_of(osc99.feed(b"e=1:p=body", big.as_bytes()));
        assert_eq!(body.chars().count(), MAX_NOTIFY_BODY);
        // Invalid base64 in the kept part drops the chunk, as before.
        assert_eq!(osc99.feed(b"e=1", b"!!!!"), None);
        // Invalid base64 beyond the cut is never decoded.
        let mut late = encode(&"y".repeat(MAX_NOTIFY_TITLE * 4));
        late.push_str(&"!".repeat(100));
        let (title, _) = text_of(osc99.feed(b"e=1", late.as_bytes()));
        assert_eq!(title.chars().count(), MAX_NOTIFY_TITLE);
        // Short payloads, padded or not, are unaffected.
        let (title, _) = text_of(osc99.feed(b"e=1", encode("hi").as_bytes()));
        assert_eq!(title, "hi");
        // An ignored type decodes nothing, so even invalid base64 is harmless.
        assert_eq!(osc99.feed(b"e=1:p=icon", b"!!!!"), None);
    }

    #[test]
    fn a_four_byte_character_at_the_cut_survives() {
        use base64::Engine as _;
        let encode = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        // Room for the title is 4 * 256 = 1024 bytes, not a multiple of 3: a cut that rounds down
        // to whole quads would split the last character.
        assert_ne!(MAX_NOTIFY_TITLE * 4 % 3, 0);
        let crab = '\u{1f980}';
        assert_eq!(crab.len_utf8(), 4);
        let mut osc99 = Osc99::default();
        let long = crab.to_string().repeat(MAX_NOTIFY_TITLE + 10);
        let (title, _) = text_of(osc99.feed(b"e=1", encode(&long).as_bytes()));
        assert_eq!(title, crab.to_string().repeat(MAX_NOTIFY_TITLE));
        // The same for a body (room 4 * 2048 bytes), in a later chunk of a pending id.
        assert_ne!(MAX_NOTIFY_BODY * 4 % 3, 0);
        assert_eq!(osc99.feed(b"i=c:d=0:p=body", b"a"), None);
        let long = crab.to_string().repeat(MAX_NOTIFY_BODY);
        let (_, body) = text_of(osc99.feed(b"i=c:e=1:p=body", encode(&long).as_bytes()));
        let want: String = std::iter::once('a')
            .chain(std::iter::repeat_n(crab, MAX_NOTIFY_BODY - 1))
            .collect();
        assert_eq!(body, want);
    }
}
