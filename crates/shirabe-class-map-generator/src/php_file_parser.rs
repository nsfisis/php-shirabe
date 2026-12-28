//! ref: composer/vendor/composer/class-map-generator/src/PhpFileParser.php sha1:4fcb50202df75f8cb41cc377b2a7bbeb7954ce41

use crate::php_file_cleaner::PhpFileCleaner;
use bstr::{BStr, BString, ByteSlice as _, ByteVec as _};
use shirabe_php_shim::{
    PHP_EOL, RuntimeException, bformat, display_to_bytes, file_exists, file_get_contents, is_file,
    is_readable, ltrim_chars, path_from_bytes, php_strip_whitespace, preg_match_all,
    str_replace_array, strpos, strrpos, strtolower, substr, trim,
};

pub struct PhpFileParser;

impl PhpFileParser {
    pub fn find_classes(path: &BStr) -> anyhow::Result<Vec<BString>> {
        let extra_types = Self::get_extra_types()?;
        let fs_path = path_from_bytes(path);

        // Use @ here instead of Silencer to actively suppress 'unhelpful' output
        // Avoid a tokenizer pass when the cleaner can process the original source.
        // Preserve tokenizer handling of shell strings.
        let raw_contents = file_get_contents(fs_path)
            .ok()
            .filter(|contents| !contents.is_empty() && strpos(contents, "`").is_none());
        let is_raw = raw_contents.is_some();
        let contents = match raw_contents
            .map_or_else(|| php_strip_whitespace(fs_path), |raw| Ok(raw.into()))
        {
            Ok(contents) if !contents.is_empty() => contents,
            stripped => {
                let mut message: BString;
                if !file_exists(fs_path) {
                    message = bformat!(
                        "File at \"{path}\" does not exist, check your classmap definitions"
                    );
                } else if !Self::is_readable(fs_path) {
                    message = bformat!("File at \"{path}\" is not readable, check its permissions");
                } else if trim(file_get_contents(fs_path).unwrap_or_default()).is_empty() {
                    // The input file was really empty and thus contains no classes
                    return Ok(vec![]);
                } else {
                    message = bformat!(
                        "File at \"{path}\" could not be parsed as PHP, it may be binary or corrupted"
                    );
                }

                if let Err(error) = stripped {
                    message = bformat!(
                        "{message}{PHP_EOL}The following message may be helpful:{PHP_EOL}{}",
                        display_to_bytes(error)
                    );
                }

                return Err(RuntimeException::new(message).into());
            }
        };

        // return early if there is no chance of matching anything in this file
        let pattern = bformat!("{{\\b(?:class|interface|trait{extra_types})\\s}}i");
        let max_matches = preg_match_all(&pattern, &contents).count();
        if max_matches == 0 {
            return Ok(vec![]);
        }

        let mut p = PhpFileCleaner::new(contents, max_matches, is_raw)?;
        let contents = p.clean();
        drop(p);

        // Regex pattern compatibility:
        // PHP uses `\b(?<![\\$:>])<keyword>` to require the keyword to start at a word boundary and
        // not be preceded by `\`, `$`, `:` or `>` (so `MyClass::class`, `$class`, `\class`,
        // `Foo->class` are skipped). The `regex` crate has no look-behind, so `\b` + the negative
        // look-behind are fused into a single consuming class `(?:^|[^...])` that excludes both the
        // identifier characters (reproducing `\b`) and the four operator characters. The consumed
        // separator lands in match group 0 only; the named groups are unaffected. The PCRE
        // possessive quantifiers (`++`, `*+`) are performance-only and become plain `+`/`*`.
        let pattern2 = bformat!(
            "{{\n            (?:\n                 (?:^|[^\\\\$:>a-zA-Z0-9_\\x7f-\\xff])(?P<type>class|interface|trait{extra_types}) \\s+ (?P<name>[a-zA-Z_\\x7f-\\xff:][a-zA-Z0-9_\\x7f-\\xff:\\-]*)\n               | (?:^|[^\\\\$:>a-zA-Z0-9_\\x7f-\\xff])(?P<ns>namespace) (?P<nsname>\\s+[a-zA-Z_\\x7f-\\xff][a-zA-Z0-9_\\x7f-\\xff]*(?:\\s*\\\\\\s*[a-zA-Z_\\x7f-\\xff][a-zA-Z0-9_\\x7f-\\xff]*)*)? \\s* [\\{{;]\n            )\n        }}ix"
        );
        let matches = preg_match_all(&pattern2, &contents);

        let mut classes = vec![];
        let mut namespace = BString::default();

        for r#match in matches {
            let ns = r#match.name("ns");
            if ns.is_some_and(|ns| !ns.is_empty()) {
                let nsname = r#match.name("nsname").unwrap_or_default();
                let mut nsname = str_replace_array(&[" ", "\t", "\r", "\n"], &[""], nsname);
                nsname.push(b'\\');
                namespace = nsname;
            } else {
                let name = r#match
                    .name("name")
                    .expect("the `name` group participates whenever `ns` does not");
                // skip anon classes extending/implementing
                if name == "extends" {
                    continue;
                }
                if name == "implements" {
                    continue;
                }

                let name: BString = if let Some(stripped) = name.strip_prefix(b":") {
                    // This is an XHP class, https://github.com/facebook/xhp
                    bformat!(
                        "xhp{}",
                        str_replace_array(&["-", ":"], &["_", "__"], stripped)
                    )
                } else if strtolower(r#match.name("type").unwrap_or_default()) == "enum" {
                    // something like:
                    //   enum Foo: int { HERP = '123'; }
                    // The regex above captures the colon, which isn't part of
                    // the class name.
                    // or:
                    //   enum Foo:int { HERP = '123'; }
                    // The regex above captures the colon and type, which isn't part of
                    // the class name.
                    if let Some(colon_pos) = strrpos(name, ":") {
                        substr(name, 0, Some(colon_pos as i64))
                    } else {
                        BString::from(name)
                    }
                } else {
                    BString::from(name)
                };

                let class_name = ltrim_chars(bformat!("{namespace}{name}"), "\\");
                classes.push(class_name);
            }
        }

        Ok(classes)
    }

    pub(crate) fn get_extra_types() -> anyhow::Result<&'static BStr> {
        static EXTRA_TYPES: std::sync::OnceLock<BString> = std::sync::OnceLock::new();
        if let Some(extra_types) = EXTRA_TYPES.get() {
            return Ok(extra_types.as_bstr());
        }

        let mut extra_types = BString::default();
        let mut extra_types_array: Vec<BString> = vec![];
        // PHP also scans for enums on HHVM 3.3 and above. That check is omitted because Shirabe
        // requires PHP 8.0 or later, while HHVM defines PHP_VERSION_ID as either 50699 or 70199:
        // https://github.com/facebook/hhvm/blob/7f5eba042d0fc390f25ed0bc4464186901bf2d6a/hphp/runtime/ext/std/ext_std_misc.cpp#L148-L159
        if shirabe_php_rpc::get_php_version()?.version_id >= 80100 {
            extra_types.push_str("|enum");
            extra_types_array = vec![BString::from("enum")];
        }

        let mut type_config = vec![
            BString::from("class"),
            BString::from("interface"),
            BString::from("trait"),
        ];
        type_config.extend(extra_types_array);
        PhpFileCleaner::set_type_config(type_config);

        Ok(EXTRA_TYPES.get_or_init(|| extra_types).as_bstr())
    }

    /// Cross-platform safe version of is_readable()
    ///
    /// This will also check for readability by reading the file as is_readable can not be trusted on network-mounts
    /// and \\wsl$ paths. See https://github.com/composer/composer/issues/8231 and https://bugs.php.net/bug.php?id=68926
    fn is_readable(path: &std::path::Path) -> bool {
        if is_readable(path) {
            return true;
        }

        if is_file(path) {
            return file_get_contents(path).is_ok();
        }

        // assume false otherwise
        false
    }
}
