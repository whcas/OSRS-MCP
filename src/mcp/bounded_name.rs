//! Shortening the untrusted names that the Wiki and gap report tools return.

/// `name` cut to `max_chars` characters, and whether it was cut.
pub(super) fn bounded_name_to(name: &str, max_chars: usize) -> (String, bool) {
    match name.char_indices().nth(max_chars) {
        Some((end, _)) => (name[..end].to_owned(), true),
        None => (name.to_owned(), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_cut_between_characters_and_says_so() {
        assert_eq!(bounded_name_to("éé", 2), ("éé".to_owned(), false));
        assert_eq!(bounded_name_to("ééé", 2), ("éé".to_owned(), true));
    }
}
