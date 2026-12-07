//! Cutting text to a size cap without splitting a character.

/// Cuts `s` to at most `max_chars` characters; true if it cut.
pub fn truncate_chars(s: &mut String, max_chars: usize) -> bool {
    match s.char_indices().nth(max_chars) {
        Some((i, _)) => {
            s.truncate(i);
            true
        }
        None => false,
    }
}

/// Cuts `s` to at most `max` bytes on a character boundary; true if it cut.
pub fn truncate_bytes(s: &mut String, max: usize) -> bool {
    if s.len() <= max {
        return false;
    }
    s.truncate(s.floor_char_boundary(max));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncation_keeps_whole_characters() {
        let mut s = "aéb".to_owned();
        assert!(!truncate_chars(&mut s, 3));
        assert!(truncate_chars(&mut s, 2));
        assert_eq!(s, "aé");
        // `é` is two bytes: a cut inside it drops the whole character.
        let mut s = "aéb".to_owned();
        assert!(!truncate_bytes(&mut s, 4));
        assert!(truncate_bytes(&mut s, 2));
        assert_eq!(s, "a");
    }
}
