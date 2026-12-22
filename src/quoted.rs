// Protect quoted speech and literal spellings. A contraction ("we're")
// or plural possessive ("the customers' models") is not a quotation.
// A leading quote is always sufficient, even before a partial ASR cut.
pub(crate) fn quoted(text: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    text.char_indices().any(|(i, c)| match c {
        '\'' | '’' => {
            let before = &text[..i];
            let after = &text[i + c.len_utf8()..];
            if !before.ends_with(word) {
                return true;
            }
            if after.starts_with(word) {
                return false;
            }
            let possessive = before
                .strip_suffix(['s', 'S'])
                .is_some_and(|prefix| prefix.ends_with(|c: char| c.is_ascii_alphabetic()))
                && after.starts_with(' ')
                && after.trim_start().starts_with(char::is_alphabetic);
            !possessive
        }
        _ => "\"`“”‘«»‹›「」『』＂".contains(c),
    })
}
