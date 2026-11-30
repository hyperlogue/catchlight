//! Zone and landmark keys. A standard key is one word, and means the same
//! on every model. An author's own key has a dot (`mystudio.tail`), which
//! no standard key ever will, so a later standard cannot change what it
//! means. One word outside the standard is a typo, or from a newer standard.

use catchlight_core::id::MAX_NAME_BYTES;

/// Whether `key` is lowercase `snake_case` words joined by dots, as every
/// key an edit writes is. A file may hold any other, which is kept.
#[must_use]
pub fn is_well_formed_key(key: &str) -> bool {
    key.len() <= MAX_NAME_BYTES && key.split('.').all(is_word)
}

/// Whether `key` is an author's own: well formed, with a dot.
#[must_use]
pub fn is_custom_key(key: &str) -> bool {
    key.contains('.') && is_well_formed_key(key)
}

fn is_word(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_lowercase())
        && word
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}
