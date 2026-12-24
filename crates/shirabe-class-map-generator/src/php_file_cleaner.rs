//! ref: composer/vendor/composer/class-map-generator/src/PhpFileCleaner.php sha1:4c87fd4b00e9797a225bb0246f618e66c835a7a1

use bstr::{BStr, BString, ByteSlice as _, ByteVec as _};
use indexmap::IndexMap;
use shirabe_php_shim::{PregMatches, bformat, preg_match, strcspn, strspn};

#[derive(Debug, Clone)]
struct TypeConfigEntry {
    name: BString,
    length: usize,
    pattern: BString,
}

static TYPE_CONFIG: std::sync::OnceLock<IndexMap<u8, TypeConfigEntry>> = std::sync::OnceLock::new();
static REJECT_CHARS: std::sync::OnceLock<BString> = std::sync::OnceLock::new();

#[derive(Debug)]
pub struct PhpFileCleaner {
    contents: BString,
    len: usize,
    max_matches: usize,
    index: usize,
    /// Whether contents are the original source rather than php_strip_whitespace() output,
    /// in which case # and // comments are still present and must be skipped here
    raw_contents: bool,
    /// Whether `#[` starts an attribute rather than a comment, which it does from PHP 8.0 on
    has_attributes: bool,
}

impl PhpFileCleaner {
    pub fn set_type_config(types: Vec<BString>) {
        let mut type_config: IndexMap<u8, TypeConfigEntry> = IndexMap::new();

        for r#type in &types {
            let first_char = r#type.as_bytes()[0];
            type_config.insert(
                first_char,
                TypeConfigEntry {
                    name: r#type.clone(),
                    length: r#type.len(),
                    // Regex pattern compatibility:
                    // PHP uses `.\b(?<![$:>])<type>` anchored (`A`): it consumes the single char
                    // before the keyword (`.`), requires a word boundary there (`\b`) and forbids
                    // that char being `$`, `:` or `>`. The `regex` crate has no look-behind, so the
                    // consumed char plus both guards collapse into one negated class
                    // `[^a-zA-Z0-9_$:>]` (the `\w` set reproducing `\b`, plus the three operators).
                    // The possessive quantifiers (`++`, `*+`) are performance-only and become plain
                    // `+`/`*`. The `A` (anchored) modifier becomes a leading `^` over the sub-slice
                    // that begins at the search offset.
                    pattern: bformat!("{{^[^a-zA-Z0-9_$:>]{}\\s+[a-zA-Z_\\x7f-\\xff:][a-zA-Z0-9_\\x7f-\\xff:\\-]*}}is", r#type),
                },
            );
        }

        let keys: BString = type_config.keys().map(|&key| key as char).collect();
        let reject_chars = bformat!("?\"'`</#{keys}");

        REJECT_CHARS.get_or_init(|| reject_chars);
        TYPE_CONFIG.get_or_init(|| type_config);
    }

    /// `raw_contents` is true if `contents` is unprocessed source, false if it went through
    /// php_strip_whitespace()
    pub fn new(
        contents: impl Into<BString>,
        max_matches: usize,
        raw_contents: bool,
    ) -> anyhow::Result<Self> {
        let contents = contents.into();
        let len = contents.len();
        Ok(PhpFileCleaner {
            contents,
            len,
            max_matches,
            index: 0,
            raw_contents,
            has_attributes: shirabe_php_rpc::get_php_version()?.version_id >= 80000,
        })
    }

    pub fn clean(&mut self) -> BString {
        let type_config = TYPE_CONFIG
            .get()
            .expect("setTypeConfig() runs before clean()");
        let reject_chars = REJECT_CHARS
            .get()
            .expect("setTypeConfig() runs before clean()");
        let mut clean = BString::default();

        'outer: while self.index < self.len {
            self.skip_to_php();
            clean.push_str("<?");

            while self.index < self.len {
                let char = self.contents[self.index];

                if char == b'?' && self.peek(b'>') {
                    clean.push_str("?>");
                    self.index += 2;
                    continue 'outer;
                }

                if matches!(char, b'"' | b'\'' | b'`') {
                    self.skip_string(char);
                    clean.push_str("null");
                    continue;
                }

                if char == b'<' && self.peek(b'<') {
                    // Regex pattern compatibility:
                    // PHP matches `<<<`, an optional quote, the identifier, then requires the
                    // closing quote to be the exact same character via `\1`. The `regex` crate has
                    // no backreferences, so the three quote states (none, `'`, `"`) are expanded
                    // into separate alternatives, each capturing the identifier in its own group.
                    if let Some(r#match) = self.r#match(
                        BStr::new(r#"{^<<<[ \t]*(?:"([a-zA-Z_\x80-\xff][a-zA-Z0-9_\x80-\xff]*)"|'([a-zA-Z_\x80-\xff][a-zA-Z0-9_\x80-\xff]*)'|([a-zA-Z_\x80-\xff][a-zA-Z0-9_\x80-\xff]*))(?:\r\n|\n|\r)}"#),
                    ) {
                        let matched_len = r#match.get(0).map(|s| s.len()).unwrap_or(0);
                        let delimiter = [1, 2, 3]
                            .iter()
                            .find_map(|i| {
                                r#match
                                    .get(*i)
                                    .filter(|s| !s.is_empty())
                                    .map(BString::from)
                            })
                            .unwrap_or_default();
                        self.index += matched_len;
                        self.skip_heredoc(delimiter.as_bstr());
                        clean.push_str("null");
                        continue;
                    }
                }

                if char == b'#' && self.raw_contents && (!self.has_attributes || !self.peek(b'[')) {
                    self.skip_to_newline(true);
                    continue;
                }

                if char == b'/' {
                    if self.peek(b'/') {
                        self.skip_to_newline(self.raw_contents);
                        continue;
                    }

                    if self.peek(b'*') {
                        self.skip_comment();
                        continue;
                    }
                }

                if self.max_matches == 1
                    && let Some(entry) = type_config.get(&char)
                {
                    let end = self.index + entry.length;
                    if end <= self.len && self.contents[self.index..end] == *entry.name.as_bytes() {
                        let offset = if self.index > 0 { self.index - 1 } else { 0 };
                        if let Some(r#match) = preg_match(&entry.pattern, &self.contents[offset..])
                        {
                            clean.extend_from_slice(r#match.get(0).unwrap_or_default());
                            return clean;
                        }
                    }
                }

                self.index += 1;
                let skip = strcspn(&self.contents[self.index..], reject_chars);
                if skip > 0 {
                    clean.push(char);
                    clean.extend_from_slice(&self.contents[self.index..self.index + skip]);
                    self.index += skip;
                } else {
                    clean.push(char);
                }
            }
        }

        clean
    }

    fn skip_to_php(&mut self) {
        while self.index < self.len {
            if self.contents[self.index] == b'<' && self.peek(b'?') {
                self.index += 2;
                break;
            }

            self.index += 1;
        }
    }

    fn skip_string(&mut self, delimiter: u8) {
        let reject_chars = [b'\\', delimiter];
        self.index += 1;
        while self.index < self.len {
            self.index += strcspn(&self.contents[self.index..], reject_chars);
            if self.index >= self.len {
                break;
            }

            let c = self.contents[self.index];
            if c == b'\\' && (self.peek(b'\\') || self.peek(delimiter)) {
                self.index += 2;
                continue;
            }

            if c == delimiter {
                self.index += 1;
                break;
            }

            self.index += 1;
        }
    }

    fn skip_comment(&mut self) {
        self.index += 2;
        while self.index < self.len {
            self.index += strcspn(&self.contents[self.index..], "*");

            if self.peek(b'/') {
                self.index += 2;
                break;
            }

            self.index += 1;
        }
    }

    /// `php_comment` is true when skipping a # or // comment, which PHP also ends at a ?> close tag
    fn skip_to_newline(&mut self, php_comment: bool) {
        loop {
            self.index += strcspn(
                &self.contents[self.index..],
                if php_comment { "\r\n?" } else { "\r\n" },
            );
            if !php_comment
                || self.index >= self.len
                || self.contents[self.index] != b'?'
                || self.peek(b'>')
            {
                return;
            }
            self.index += 1;
        }
    }

    fn skip_heredoc(&mut self, delimiter: &BStr) {
        let first_delimiter_char = delimiter[0];
        let delimiter_length = delimiter.len();

        while self.index < self.len {
            let c = self.contents[self.index];

            // check if we find the delimiter after some spaces/tabs
            match c {
                b'\t' | b' ' => {
                    self.index += 1;
                    continue;
                }
                _ if c == first_delimiter_char => {
                    let end = self.index + delimiter_length;
                    if end <= self.len && self.contents[self.index..end] == **delimiter {
                        // Regex pattern compatibility:
                        // PHP follows the delimiter with a negative lookahead
                        // `(?![a-zA-Z0-9_\x80-\xff])` to ensure it isn't a prefix of a longer
                        // identifier. The `regex` crate has no look-around, so the boundary is
                        // checked directly on the next byte instead.
                        let next_is_identifier_byte = self
                            .contents
                            .get(end)
                            .map(|&b| b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80)
                            .unwrap_or(false);
                        if !next_is_identifier_byte {
                            self.index += delimiter_length;
                            return;
                        }
                    }
                }
                _ => {}
            }

            // skip the rest of the line
            self.skip_to_newline(false);

            // skip newlines
            self.index += strspn(&self.contents[self.index..], "\r\n");
        }
    }

    fn peek(&self, char: u8) -> bool {
        self.index + 1 < self.len && self.contents[self.index + 1] == char
    }

    // Regex pattern compatibility:
    // PHP runs `$regex` anchored (`A`) at `$this->index`, so it must match starting exactly there.
    // The `regex` crate anchors only at the head of the haystack, so the search runs over the part
    // of the contents that begins at the index and the patterns carry a leading `^` instead of the
    // `A` modifier.
    fn r#match(&self, regex: &BStr) -> Option<PregMatches<'_>> {
        preg_match(regex, &self.contents[self.index..])
    }
}
