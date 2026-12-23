//! Tells whether a chunk of template calls carries readable text in its named
//! arguments.
//!
//! A [`ChunkKind::TemplateOnly`](super::ChunkKind::TemplateOnly) chunk such as
//! an infobox can still hold sentences the author wrote as `|name = value`
//! arguments, which a reader and a text search see as written. What the
//! template would render from them is never produced here. Only a named
//! argument whose own words, outside nested templates, reach a short
//! sentence's length counts; positional arguments are names, titles and numbers
//! that a template looks up, so they never do.
//!
//! The answer is a property of the text, not of what a judgement needs: it says
//! that some argument is readable, not that it holds a particular fact.

use super::scan::{self, Literal};

/// Fewest words a named argument must hold to count as text. Shorter values
/// are names, file names, dates, quantities and flags such as `Copper ore`,
/// `the Moons of Peril` or `25 November 2026`. Four words already admit
/// name-like arguments on a real snapshot; five is a judgement call, not a
/// measured optimum.
const MIN_WORDS: usize = 5;

/// The longest parameter name accepted. A longer span before an `=` is prose
/// that happens to contain one.
const MAX_NAME_BYTES: usize = 40;

/// Whether any top-level template call in `text` has a named argument with at
/// least [`MIN_WORDS`] words of its own text.
pub(super) fn has_argument_prose(text: &str) -> bool {
    call_bodies(text).into_iter().any(|body| {
        split_top_level(body, b'|')
            .into_iter()
            .skip(1)
            .filter_map(named_value)
            .any(|value| word_count(value) >= MIN_WORDS)
    })
}

/// The text between the braces of every outermost `{{...}}` call, in order.
/// A call that is never closed is ignored.
fn call_bodies(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut bodies = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        let rest = &bytes[index..];
        if let Some(literal) = scan::literal_at(rest) {
            index += literal.len();
        } else if rest.starts_with(b"{{") {
            if depth == 0 {
                start = index + 2;
            }
            depth += 1;
            index += 2;
        } else if rest.starts_with(b"}}") && depth > 0 {
            depth -= 1;
            if depth == 0 {
                bodies.push(&text[start..index]);
            }
            index += 2;
        } else {
            index += 1;
        }
    }
    bodies
}

/// Splits `text` at every `separator` that is outside nested templates, links,
/// comments and literal tags.
fn split_top_level(text: &str, separator: u8) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut parts = Vec::new();
    let mut part_start = 0;
    let mut braces = 0usize;
    let mut brackets = 0usize;
    let mut index = 0;
    while index < bytes.len() {
        let rest = &bytes[index..];
        if let Some(literal) = scan::literal_at(rest) {
            index += literal.len();
        } else if rest.starts_with(b"{{") {
            braces += 1;
            index += 2;
        } else if rest.starts_with(b"}}") {
            braces = braces.saturating_sub(1);
            index += 2;
        } else if rest.starts_with(b"[[") {
            brackets += 1;
            index += 2;
        } else if rest.starts_with(b"]]") {
            brackets = brackets.saturating_sub(1);
            index += 2;
        } else {
            if bytes[index] == separator && braces == 0 && brackets == 0 {
                parts.push(&text[part_start..index]);
                part_start = index + 1;
            }
            index += 1;
        }
    }
    parts.push(&text[part_start..]);
    parts
}

/// The value of a `name = value` argument, or `None` for a positional one.
/// The value is everything after the first top-level `=`, which may hold more.
fn named_value(argument: &str) -> Option<&str> {
    let name = split_top_level(argument, b'=').into_iter().next()?;
    let value = argument.get(name.len() + 1..)?;
    let name = name.trim();
    let is_name = !name.is_empty() && name.len() <= MAX_NAME_BYTES && !name.contains('\n');
    is_name.then_some(value)
}

/// How many words of the value are visible text: nested templates and comments
/// disappear, a link shows its label or else its target, and tags are dropped.
fn word_count(value: &str) -> usize {
    visible_text(value)
        .split(|character: char| !character.is_alphabetic() && character != '\'')
        .filter(|word| word.chars().filter(|c| c.is_alphabetic()).count() >= 2)
        .count()
}

fn visible_text(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut text = String::with_capacity(value.len());
    let mut braces = 0usize;
    let mut index = 0;
    while index < bytes.len() {
        let rest = &bytes[index..];
        if let Some(literal) = scan::literal_at(rest) {
            if braces == 0 && matches!(literal, Literal::Raw(_)) {
                text.push(' ');
            }
            index += literal.len();
        } else if rest.starts_with(b"{{") {
            braces += 1;
            index += 2;
        } else if rest.starts_with(b"}}") {
            braces = braces.saturating_sub(1);
            index += 2;
        } else if rest.starts_with(b"[[") {
            index += 2 + link_label_start(&value[index + 2..]);
        } else if braces == 0 {
            index += push_visible(&mut text, &value[index..]);
        } else {
            index += 1;
        }
    }
    text
}

/// Skips a link's target when it has a label, returning how many bytes to
/// skip past the opening brackets.
fn link_label_start(after_brackets: &str) -> usize {
    let target_end = after_brackets
        .find(['|', ']', '\n'])
        .unwrap_or(after_brackets.len());
    if after_brackets.as_bytes().get(target_end) == Some(&b'|') {
        target_end + 1
    } else {
        0
    }
}

/// Appends the character at the start of `rest` unless it is markup, and
/// returns its length.
fn push_visible(text: &mut String, rest: &str) -> usize {
    let mut characters = rest.chars();
    let Some(character) = characters.next() else {
        return 1;
    };
    match character {
        '<' => {
            let tag_len = rest.find('>').map_or(1, |end| end + 1);
            text.push(' ');
            tag_len
        }
        '|' | ']' | '*' | '#' | ':' | ';' => {
            text.push(' ');
            character.len_utf8()
        }
        _ => {
            text.push(character);
            character.len_utf8()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_argument_with_sentences_counts() {
        assert!(has_argument_prose(
            "{{Quest details\n|start = Talk to the gardener by the pig pen.\n}}"
        ));
    }

    #[test]
    fn short_named_values_such_as_names_dates_and_quantities_do_not() {
        for text in [
            "{{StoreLine|name=Copper ore|stock=100|restock=200}}",
            "{{Subject changes|date = 25 November 2026|update = Quest Week}}",
            "{{Infobox|image=[[File:Axe.png|thumb]]|weight=2.2 kg}}",
            "{{Combat list|Moons of Peril|mobname=the Moons of Peril}}",
        ] {
            assert!(!has_argument_prose(text), "{text:?}");
        }
    }

    #[test]
    fn positional_arguments_never_count_however_long() {
        for text in [
            "{{Mmgsection|Smelting iron bars at Blast Furnace|Smelting steel bars at Blast Furnace}}",
            "{{Uses facility list|Blast Furnace}}",
            "{{Main|Calculator:Farming/Herbs}}",
        ] {
            assert!(!has_argument_prose(text), "{text:?}");
        }
    }

    #[test]
    fn words_inside_nested_templates_do_not_count_but_text_beside_them_does() {
        let only_nested =
            "{{Box|req = {{SCP|Thieving|40|link=yes}} {{Boostable|no}} {{Questreqstart|no}}}}";
        assert!(!has_argument_prose(only_nested));
        let beside = "{{Box|req = Thieving level forty is {{Boostable|no}} required here}}";
        assert!(has_argument_prose(beside));
    }

    #[test]
    fn a_link_contributes_its_label_and_a_bare_link_its_target() {
        assert!(has_argument_prose(
            "{{Box|start = Talk to [[Martin the Master Gardener|Martin]] by the pen}}"
        ));
        assert!(!has_argument_prose(
            "{{Box|see = [[Martin the Master Gardener|Martin]]}}"
        ));
        assert!(has_argument_prose(
            "{{Box|see = [[Martin the Master Gardener of Draynor Village]]}}"
        ));
    }

    #[test]
    fn a_pipe_inside_a_link_or_nested_call_does_not_end_the_argument() {
        assert!(has_argument_prose(
            "{{Box|note = Needs [[Pestle and mortar|a pestle]] and {{Item|vial|1}} before starting}}"
        ));
    }

    #[test]
    fn list_markers_and_line_breaks_inside_a_value_are_ignored() {
        assert!(has_argument_prose(
            "{{Box\n|items = *[[Dramen staff|Dramen]] or [[Lunar staff]]\n*Vial of water\n|x=1\n}}"
        ));
    }

    #[test]
    fn a_value_may_contain_further_equals_signs() {
        assert!(has_argument_prose(
            "{{Box|note = level = forty is required to finish}}"
        ));
    }

    #[test]
    fn long_prose_before_an_equals_sign_is_not_a_parameter_name() {
        assert!(!has_argument_prose(
            "{{Box|this long sentence stands in the place of a name = x}}"
        ));
    }

    #[test]
    fn comments_and_nested_text_in_comments_are_not_visible() {
        assert!(!has_argument_prose(
            "{{Box|note = <!-- these words are hidden from readers entirely -->}}"
        ));
    }

    #[test]
    fn every_top_level_call_is_checked() {
        assert!(has_argument_prose(
            "{{A|x=1}}\n{{B|note = this second call holds a sentence}}"
        ));
    }

    #[test]
    fn unclosed_and_hostile_text_neither_panics_nor_counts() {
        for text in [
            "{{Box|note = words words words words",
            "}}|a = b b b b b b}}",
            "{{{{{{",
            "{{A|[[B|C",
            "{{A|é = ééé ééé ééé ééé}}",
            "",
        ] {
            let _ = has_argument_prose(text);
        }
        assert!(!has_argument_prose("{{Box|note = words words words words"));
    }

    #[test]
    fn scanning_a_large_hostile_text_stays_linear_enough() {
        let text = format!("{{{{A|b={}}}}}", "[[".repeat(5_000));
        assert!(!has_argument_prose(&text));
    }
}
