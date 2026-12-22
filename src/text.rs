//! Text shared by selecting, Alignment and Rendering.

use std::ops::Range;

/// Decode the entities that matter in text already cut out of its markup.
pub(crate) fn html_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        match rest
            .find(';')
            .and_then(|end| Some((decode_entity(&rest[1..end])?, end + 1)))
        {
            Some((decoded, end)) => {
                out.push(decoded);
                rest = &rest[end..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn decode_entity(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        _ => {
            let number = entity.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

/// Splits text into the tokens Alignment compares: ASCII words without case,
/// and every other letter or pictograph alone, since CJK has no word spaces.
///
/// Feed it text in pieces. A word may span pieces, so that `f<b>oo</b>` is one
/// token; [`Tokenizer::end_word`] marks where the page itself separates words.
#[derive(Default)]
pub(crate) struct Tokenizer {
    tokens: Tokens,
    word: u64,
}

#[derive(Default)]
pub(crate) struct Tokens {
    /// A hash for each token; equal tokens have equal hashes.
    pub hashes: Vec<u64>,
    /// The letters of all tokens, and where each token's end.
    pub letters: Vec<char>,
    pub ends: Vec<usize>,
}

impl Tokens {
    pub fn len(&self) -> usize {
        self.hashes.len()
    }

    pub fn letters_of(&self, token: usize) -> Range<usize> {
        let start = token.checked_sub(1).map_or(0, |before| self.ends[before]);
        start..self.ends[token]
    }

    fn push(&mut self, hash: u64) {
        self.hashes.push(hash);
        self.ends.push(self.letters.len());
    }
}

const HASH_SEED: u64 = 0xcbf2_9ce4_8422_2325;
const HASH_PRIME: u64 = 0x0000_0100_0000_01b3;

impl Tokenizer {
    pub fn feed(&mut self, text: &str) {
        for character in text.chars() {
            if character.is_ascii_alphanumeric() {
                let letter = character.to_ascii_lowercase();
                self.tokens.letters.push(letter);
                let byte = u64::from(letter);
                let word = if self.word == 0 { HASH_SEED } else { self.word };
                self.word = (word ^ byte).wrapping_mul(HASH_PRIME) | 1;
            } else if !matches!(character, '*' | '`' | '\\') {
                // Those three are Markdown's own marks and escapes. They are
                // ignored on both sides rather than told apart from content.
                self.end_word();
                if !character.is_ascii() && is_content(character) {
                    self.tokens.letters.push(character);
                    self.tokens.push(u64::from(character) << 1);
                }
            }
        }
    }

    pub fn end_word(&mut self) {
        if self.word != 0 {
            self.tokens.push(self.word);
            self.word = 0;
        }
    }

    /// How many tokens are complete.
    pub fn count(&self) -> usize {
        self.tokens.len()
    }

    pub fn finish(mut self) -> Tokens {
        self.end_word();
        self.tokens
    }
}

fn is_content(character: char) -> bool {
    character.is_alphanumeric()
        || matches!(character, '\u{2190}'..='\u{2bff}' | '\u{1f000}'..='\u{1faff}')
}

/// Icon fonts put their glyphs in the private use area; they mean nothing as text.
pub(crate) fn is_private_use(character: char) -> bool {
    matches!(character, '\u{e000}'..='\u{f8ff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(pieces: &[&str]) -> Vec<u64> {
        let mut tokenizer = Tokenizer::default();
        for piece in pieces {
            tokenizer.feed(piece);
        }
        tokenizer.finish().hashes
    }

    #[test]
    fn a_word_split_by_markup_is_one_token() {
        assert_eq!(tokens(&["Foo", "bar baz"]), tokens(&["foobar", " BAZ"]));
        assert_eq!(tokens(&["foo**bar**"]), tokens(&["foobar"]));
        assert_ne!(tokens(&["foo bar"]), tokens(&["foobar"]));
    }

    #[test]
    fn cjk_characters_are_tokens_and_punctuation_is_not() {
        assert_eq!(tokens(&["小组，会议。"]).len(), 4);
        assert_eq!(tokens(&["— “” …"]).len(), 0);
    }

    #[test]
    fn unescape_resolves_known_entities_and_keeps_the_rest() {
        assert_eq!(
            html_unescape("a &amp;&lt; b &#39;c&#x27; &nbsp;"),
            "a &< b 'c' \u{a0}"
        );
        assert_eq!(
            html_unescape("bare & ampersand &unknown;"),
            "bare & ampersand &unknown;"
        );
    }
}
