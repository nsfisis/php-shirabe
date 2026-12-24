//! ref: composer/src/Composer/Json/JsonFile.php sha1:0df079059dfd6a721bb843c7bcf3764b425be53a

use crate::downloader::TransportException;
use crate::io::{IOInterface, IOInterfaceWrite};
use crate::json::JsonValidationException;
use crate::util::{Filesystem, HttpDownloader, StreamContextOptions};
use bstr::{BStr, BString, ByteSlice as _, ByteVec as _};
use shirabe_php_shim::{
    Catch as _, Error, InvalidArgumentException, JSON_PRETTY_PRINT, JSON_UNESCAPED_SLASHES,
    JSON_UNESCAPED_UNICODE, PhpJson, PhpMixed, PhpProp, RuntimeException, UnexpectedValueException,
    bformat, dirname, display_to_bytes, error_message, file_exists, file_get_contents,
    file_put_contents, is_dir, is_file, json_decode_assoc, json_decode_obj, json_encode_ex,
    ltrim_chars, mkdir, path_from_bytes, path_to_bytes, php_regex, php_str, preg_is_match,
    preg_match, preg_replace_with_limit_and_count, rawurldecode, realpath, sprintf, str_replace,
    strpos, usleep, utf8_text,
};
use shirabe_seld_json_lint::{ParsingException, ParsingExceptionDetails};

#[derive(Debug, Clone)]
pub struct JsonEncodeOptions {
    pub unescaped_slashes: bool,
    pub pretty_print: bool,
    pub unescaped_unicode: bool,
    pub indent: BString,
}

impl Default for JsonEncodeOptions {
    fn default() -> Self {
        Self {
            unescaped_slashes: true,
            pretty_print: true,
            unescaped_unicode: true,
            indent: BString::from(JsonFile::INDENT_DEFAULT),
        }
    }
}

impl JsonEncodeOptions {
    pub fn none() -> Self {
        Self {
            unescaped_slashes: false,
            pretty_print: false,
            unescaped_unicode: false,
            indent: BString::from(JsonFile::INDENT_DEFAULT),
        }
    }

    fn to_flags(&self) -> i64 {
        let mut flags = 0;
        if self.unescaped_slashes {
            flags |= JSON_UNESCAPED_SLASHES;
        }
        if self.pretty_print {
            flags |= JSON_PRETTY_PRINT;
        }
        if self.unescaped_unicode {
            flags |= JSON_UNESCAPED_UNICODE;
        }
        flags
    }
}

/// Reads/writes json files.
#[derive(Debug)]
pub struct JsonFile {
    path: std::path::PathBuf,
    http_downloader: Option<std::rc::Rc<HttpDownloader>>,
    io: Option<std::rc::Rc<dyn IOInterface>>,
    indent: PhpProp<BString>,
}

impl JsonFile {
    pub const LAX_SCHEMA: i64 = 1;
    pub const STRICT_SCHEMA: i64 = 2;
    pub const AUTH_SCHEMA: i64 = 3;
    pub const LOCK_SCHEMA: i64 = 4;

    pub const INDENT_DEFAULT: &'static BStr = php_str(b"    ");

    pub const CONFLICTED_CONTENT_HASH: &'static BStr =
        php_str(b"VCS merge conflict detected. Please run `shirabe update --lock`.");

    /// PHP points these at Composer's res/ directory; here the schemas are embedded in the
    /// binary and SchemaRetriever resolves these URIs back to the constants below. The res/
    /// path segment matters: composer-lock-schema.json reaches the composer schema through the
    /// relative reference "./composer-schema.json", which must resolve to COMPOSER_SCHEMA_PATH.
    pub const COMPOSER_SCHEMA_PATH: &'static BStr = php_str(b"shirabe:///res/composer-schema.json");
    pub const LOCK_SCHEMA_PATH: &'static BStr =
        php_str(b"shirabe:///res/composer-lock-schema.json");

    // ref: composer/res/composer-schema.json sha1:15dbe2716a47efc83cc6dc0dd4388f0e0977bd5f
    pub const COMPOSER_SCHEMA_JSON: &'static [u8] =
        include_bytes!("../../../../composer/res/composer-schema.json");
    // ref: composer/res/composer-lock-schema.json sha1:ca08fe414ed26c0f1f489c7bb2639ced310fad3d
    const LOCK_SCHEMA_JSON: &'static [u8] =
        include_bytes!("../../../../composer/res/composer-lock-schema.json");

    /// Initializes json file reader/parser.
    pub fn new(
        path: impl AsRef<std::path::Path>,
        http_downloader: Option<std::rc::Rc<HttpDownloader>>,
        io: Option<std::rc::Rc<dyn IOInterface>>,
    ) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        if http_downloader.is_none()
            && preg_is_match(php_regex!(r"{^https?://}i"), path_to_bytes(&path))
        {
            return Err(InvalidArgumentException::new(BString::from(
                "http urls require a HttpDownloader instance to be passed",
            ))
            .into());
        }
        Ok(Self {
            path,
            http_downloader,
            io,
            indent: PhpProp::new(BString::from(Self::INDENT_DEFAULT)),
        })
    }

    pub fn get_path(&self) -> &std::path::Path {
        &self.path
    }

    /// Checks whether json file exists.
    pub fn exists(&self) -> bool {
        is_file(&self.path)
    }

    /// Reads json file.
    pub fn read(&self) -> anyhow::Result<PhpMixed> {
        let json: Option<Vec<u8>> = match (|| -> anyhow::Result<Option<Vec<u8>>> {
            if let Some(http_downloader) = &self.http_downloader {
                Ok(http_downloader
                    .get(path_to_bytes(&self.path), StreamContextOptions::new())?
                    .get_body()
                    .map(<[u8]>::to_vec))
            } else {
                if !Filesystem::is_readable(&self.path) {
                    return Err(RuntimeException::new(bformat!(
                        "The file \"{}\" is not readable.",
                        self.path
                    ))
                    .into());
                }
                if let Some(io) = &self.io
                    && io.is_debug()
                {
                    let mut realpath_info = BString::default();
                    if let Some(realpath) = realpath(&self.path)
                        && realpath.as_os_str() != self.path.as_os_str()
                    {
                        realpath_info = bformat!(" ({realpath})");
                    }
                    io.write_error(bformat!("Reading {}{realpath_info}", self.path));
                }
                Ok(file_get_contents(&self.path).ok())
            }
        })() {
            Ok(j) => j,
            Err(e) => {
                if let Some(te) = e.catch::<TransportException>() {
                    let message = te.get_message().to_owned();
                    return Err(RuntimeException::with_code_and_previous(
                        message,
                        0,
                        Some(std::sync::Arc::new(e)),
                    )
                    .into());
                }
                // `catch (\Exception)` leaves an \Error to propagate.
                if e.is_instanceof::<Error>() {
                    return Err(e);
                }
                return Err(RuntimeException::new(bformat!(
                    "Could not read {}\n\n{}",
                    self.path,
                    error_message(&e)
                ))
                .into());
            }
        };

        let json = match json {
            Some(j) => j,
            None => {
                return Err(RuntimeException::new(bformat!("Could not read {}", self.path)).into());
            }
        };

        self.indent.set(Self::detect_indenting(Some(&json)));

        Self::parse_json(Some(&json), Some(path_to_bytes(&self.path).as_bstr()))
    }

    pub fn write(&self, hash: PhpMixed) -> anyhow::Result<()> {
        self.write_with_options(hash, JsonEncodeOptions::default())
    }

    pub fn write_with_options(
        &self,
        hash: PhpMixed,
        options: JsonEncodeOptions,
    ) -> anyhow::Result<()> {
        let options = JsonEncodeOptions {
            indent: self.indent.cloned(),
            ..options
        };

        if self.path.as_os_str() == "php://memory" {
            file_put_contents(
                &self.path,
                Self::encode_with_options(&hash, options)?.as_bytes(),
            );

            return Ok(());
        }

        let dir = dirname(path_to_bytes(&self.path));
        if !is_dir(path_from_bytes(&dir)) {
            if file_exists(path_from_bytes(&dir)) {
                return Err(UnexpectedValueException::new(bformat!(
                    "{} exists and is not a directory.",
                    realpath(path_from_bytes(&dir)).unwrap_or_default()
                ))
                .into());
            }
            if mkdir(path_from_bytes(&dir), 0o777, true).is_err() {
                return Err(UnexpectedValueException::new(bformat!(
                    "{dir} does not exist and could not be created."
                ))
                .into());
            }
        }

        let mut retries = 3;
        while retries > 0 {
            retries -= 1;
            let attempt: anyhow::Result<()> = (|| -> anyhow::Result<()> {
                self.file_put_contents_if_modified(
                    &self.path,
                    bformat!(
                        "{}{}",
                        Self::encode_with_options(&hash, options.clone())?,
                        if options.pretty_print { "\n" } else { "" }
                    )
                    .as_bstr(),
                )?;
                Ok(())
            })();
            match attempt {
                Ok(_) => break,
                Err(e) => {
                    if retries > 0 {
                        usleep(500_000);
                        continue;
                    }

                    return Err(e);
                }
            }
        }

        Ok(())
    }

    /// Modify file properties only if content modified
    fn file_put_contents_if_modified(
        &self,
        path: &std::path::Path,
        content: &BStr,
    ) -> anyhow::Result<Option<i64>> {
        let current_content = file_get_contents(path).ok();
        if current_content.is_none() || current_content.as_deref() != Some(content.as_bytes()) {
            return Ok(Filesystem::safe_file_put_contents(path, content));
        }

        Ok(Some(0))
    }

    /// Validates the schema of the current json file according to composer-schema.json rules
    pub fn validate_schema(&self, schema: i64, schema_file: Option<&BStr>) -> anyhow::Result<bool> {
        if !Filesystem::is_readable(&self.path) {
            return Err(RuntimeException::new(bformat!(
                "The file \"{}\" is not readable.",
                self.path
            ))
            .into());
        }
        let content = file_get_contents(&self.path).unwrap_or_default();
        let data = json_decode_obj(&content)?;

        if matches!(data, PhpMixed::Null) && content != b"null" {
            Self::validate_syntax(&content, Some(path_to_bytes(&self.path).as_bstr()))?;
        }

        Self::validate_json_schema(
            path_to_bytes(&self.path).as_bstr(),
            &data,
            schema,
            schema_file,
        )
    }

    /// Validates the schema of the current json file according to composer-schema.json rules
    pub fn validate_json_schema(
        source: &BStr,
        data: &PhpMixed,
        schema: i64,
        schema_file: Option<&BStr>,
    ) -> anyhow::Result<bool> {
        let mut is_composer_schema_file = false;
        let mut schema_file: BString = match schema_file {
            Some(f) => f.to_owned(),
            None => {
                if schema == Self::LOCK_SCHEMA {
                    Self::LOCK_SCHEMA_PATH.into()
                } else {
                    is_composer_schema_file = true;
                    Self::COMPOSER_SCHEMA_PATH.into()
                }
            }
        };

        // Prepend with file:// only when not using a special schema already (e.g. in the phar)
        if strpos(&schema_file, "://").is_none() {
            schema_file = bformat!("file://{schema_file}");
        }
        schema_file = encode_file_schema_reference(schema_file.as_bstr());

        // PHP: $schemaData = (object) ['$ref' => $schemaFile, '$schema' => "https://json-schema.org/draft-04/schema#"];
        // A string-keyed `PhpMixed::Array` serializes as a JSON object, matching the (object) cast.
        let mut schema_data: PhpMixed = {
            let mut m = indexmap::IndexMap::new();
            m.insert("$ref".into(), PhpMixed::string(schema_file.clone()));
            m.insert(
                "$schema".into(),
                PhpMixed::string(BString::from("https://json-schema.org/draft-04/schema#")),
            );
            PhpMixed::Array(m)
        };

        if schema == Self::STRICT_SCHEMA && is_composer_schema_file {
            schema_data = json_decode_obj(Self::COMPOSER_SCHEMA_JSON)?;
            if let PhpMixed::Object(map) = &mut schema_data {
                map.insert("additionalProperties".into(), PhpMixed::Bool(false));
                map.insert(
                    "required".into(),
                    PhpMixed::List(vec![
                        PhpMixed::string(BString::from("name")),
                        PhpMixed::string(BString::from("description")),
                    ]),
                );
            }
        } else if schema == Self::AUTH_SCHEMA && is_composer_schema_file {
            let mut m = indexmap::IndexMap::new();
            m.insert(
                "$ref".into(),
                PhpMixed::string(bformat!("{schema_file}#/properties/config")),
            );
            m.insert(
                "$schema".into(),
                PhpMixed::string(BString::from("https://json-schema.org/draft-04/schema#")),
            );
            schema_data = PhpMixed::Array(m);
        }

        // convert assoc arrays to objects
        let schema_value = serde_json::to_value(PhpJson::new(&schema_data))?;
        let data_value = serde_json::to_value(PhpJson::new(data))?;
        let validator = jsonschema::options()
            .with_retriever(SchemaRetriever)
            .build(&schema_value)
            .map_err(|e| RuntimeException::new(display_to_bytes(&e)))?;

        let errors: Vec<BString> = validator
            .iter_errors(&data_value)
            .map(|error| {
                let mut property =
                    str_replace("/", ".", ltrim_chars(error.instance_path().as_str(), "/"));
                // A missing required property is reported against its parent object, so the
                // instance path is the parent (empty at the root). Composer points the error at
                // the missing property itself, so append its name to match the `PROPERTY : MESSAGE`
                // shape.
                if let jsonschema::error::ValidationErrorKind::Required { property: missing } =
                    error.kind()
                    && let Some(name) = missing.as_str()
                {
                    if property.is_empty() {
                        property = BString::from(name);
                    } else {
                        property = bformat!("{property}.{name}");
                    }
                }
                if property.is_empty() {
                    display_to_bytes(&error)
                } else {
                    bformat!("{property} : {}", display_to_bytes(&error))
                }
            })
            .collect();

        if !errors.is_empty() {
            return Err(JsonValidationException::new(
                bformat!("\"{source}\" does not match the expected JSON schema"),
                errors,
            )
            .into());
        }

        Ok(true)
    }

    pub fn encode<T: serde::Serialize + ?Sized>(data: &T) -> anyhow::Result<BString> {
        Self::encode_with_options(data, JsonEncodeOptions::default())
    }

    pub fn encode_with_options<T: serde::Serialize + ?Sized>(
        data: &T,
        options: JsonEncodeOptions,
    ) -> anyhow::Result<BString> {
        let json = json_encode_ex(data, options.to_flags()).map_err(|err| {
            RuntimeException::new(bformat!("JSON encoding failed: {}", error_message(&err)))
        })?;

        if options.pretty_print && options.indent != Self::INDENT_DEFAULT {
            // Pretty printing and not using default indentation
            let indent_owned = options.indent;
            // preg_replace_callback('#^ {4,}#m', ...)
            let mut indented = BString::default();
            for line in json.split_inclusive(|b| *b == b'\n') {
                let spaces = line.iter().take_while(|b| **b == b' ').count();
                if spaces >= 4 {
                    indented.push_str(indent_owned.repeat(spaces / 4));
                    indented.push_str(&line[spaces..]);
                } else {
                    indented.push_str(line);
                }
            }
            return Ok(indented);
        }

        Ok(json)
    }

    /// Parses json string and returns hash.
    pub fn parse_json(
        json: Option<impl AsRef<[u8]>>,
        file: Option<&BStr>,
    ) -> anyhow::Result<PhpMixed> {
        let json = match &json {
            None => return Ok(PhpMixed::Null),
            Some(j) => j.as_ref(),
        };
        let mut data = json_decode_assoc(json)?;
        // PHP: `null === $data && JSON_ERROR_NONE !== json_last_error()`, i.e. the decode produced
        // null because of an error rather than because the input was the literal `null`.
        // json_decode_assoc swallows the error into PhpMixed::Null, so detect the failure by
        // comparing the source against `null`, mirroring validateSchema's own
        // `'null' !== $content` check.
        if matches!(data, PhpMixed::Null) && json != b"null" {
            // attempt resolving simple conflicts in lock files so that one can run `composer update --lock` and get a valid lock file
            if let Some(file) = file
                && file.ends_with(b".lock")
                && json.contains_str("\"content-hash\"")
            {
                let mut count: usize = 0;
                let replaced = preg_replace_with_limit_and_count(
                    php_regex!(
                        r#"{\r?\n<<<<<<< [^\r\n]+\r?\n\s+"content-hash": *"[0-9a-f]+", *\r?\n(?:\|{7} [^\r\n]+\r?\n\s+"content-hash": *"[0-9a-f]+", *\r?\n)?=======\r?\n\s+"content-hash": *"[0-9a-f]+", *\r?\n>>>>>>> [^\r\n]+(\r?\n)}"#
                    ),
                    bformat!(
                        "    \"content-hash\": \"{}\",$1",
                        Self::CONFLICTED_CONTENT_HASH
                    ),
                    json,
                    -1,
                    Some(&mut count),
                );
                if count == 1 {
                    data = json_decode_assoc(&replaced)?;
                    if !matches!(data, PhpMixed::Null) {
                        return Ok(data);
                    }
                }
            }

            Self::validate_syntax(json, file)?;
        }

        Ok(data)
    }

    /// Validates the syntax of a JSON string
    fn validate_syntax(json: &[u8], file: Option<&BStr>) -> anyhow::Result<bool> {
        // PHP's linter checks the syntax byte-wise and leaves the encoding to the json_decode()
        // that ran before. A lossy decode keeps the syntax and the line numbers intact, so it
        // stands in for the former, and the UTF-8 check below for the latter.
        let mut lossy = Vec::with_capacity(json.len());
        for chunk in json.utf8_chunks() {
            lossy.extend_from_slice(chunk.valid().as_bytes());
            if !chunk.invalid().is_empty() {
                lossy.extend_from_slice("\u{FFFD}".as_bytes());
            }
        }
        // TODO(php-semantics): make json_decode() returns an error object with details.
        let error = match serde_json::from_slice::<serde_json::Value>(&lossy) {
            Ok(_) => {
                if utf8_text(json).is_none() {
                    return Err(UnexpectedValueException::new(match file {
                        None => BString::from("The input is not UTF-8, could not parse as JSON"),
                        Some(file) => {
                            bformat!("\"{file}\" is not UTF-8, could not parse as JSON")
                        }
                    })
                    .into());
                }

                return Ok(true);
            }
            Err(e) => e,
        };

        let details = ParsingExceptionDetails {
            line: Some(error.line() as i64),
            ..Default::default()
        };
        Err(match file {
            None => ParsingException::new(
                bformat!(
                    "The input does not contain valid JSON\n{}",
                    display_to_bytes(&error)
                ),
                details,
            ),
            Some(file) => ParsingException::new(
                bformat!(
                    "\"{file}\" does not contain valid JSON\n{}",
                    display_to_bytes(&error)
                ),
                details,
            ),
        }
        .into())
    }

    pub fn detect_indenting(json: Option<&[u8]>) -> BString {
        if let Some(m) = preg_match(php_regex!(r##"#^([ \t]+)"#m"##), json.unwrap_or_default()) {
            return BString::from(m.get(1).unwrap_or_default());
        }

        BString::from(Self::INDENT_DEFAULT)
    }
}

/// jsonschema holds a schema reference as a text URI, while PHP reads a `file://` reference as the
/// path it spells, whatever its bytes. The path is carried percent-encoded, and `SchemaRetriever`
/// decodes it. `#` still starts a fragment, as it does in `JsonSchema\Uri\UriResolver`.
fn encode_file_schema_reference(reference: &BStr) -> BString {
    let Some(path) = reference.strip_prefix(b"file://") else {
        return reference.to_owned();
    };
    let mut encoded = BString::from("file://");
    for &byte in path {
        if byte.is_ascii_alphanumeric() || b"-._~/:#".contains(&byte) {
            encoded.push(byte);
        } else {
            encoded.extend_from_slice(&sprintf("%%%02X", &[PhpMixed::Int(i64::from(byte))]));
        }
    }
    encoded
}

#[derive(Debug)]
struct SchemaRetriever;

impl jsonschema::Retrieve for SchemaRetriever {
    #[expect(clippy::disallowed_types, reason = "imposed by jsonschema::Retrieve")]
    #[expect(clippy::disallowed_macros, reason = "the error goes through core::fmt")]
    fn retrieve(
        &self,
        uri: &jsonschema::Uri<String>,
    ) -> anyhow::Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
        match uri.scheme().as_str() {
            "shirabe" => {
                let contents = match uri.path().as_str() {
                    "/res/composer-schema.json" => JsonFile::COMPOSER_SCHEMA_JSON,
                    "/res/composer-lock-schema.json" => JsonFile::LOCK_SCHEMA_JSON,
                    path => return Err(format!("Unknown embedded resource {path}").into()),
                };
                Ok(serde_json::from_slice(contents)?)
            }
            "file" => {
                let path = rawurldecode(uri.path().as_str());
                let file = std::fs::File::open(path_from_bytes(&path))?;
                Ok(serde_json::from_reader(std::io::BufReader::new(file))?)
            }
            scheme => Err(format!("Unknown scheme {scheme}").into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg_attr(
        target_vendor = "apple",
        ignore = "APFS rejects file names that are not valid UTF-8 with EILSEQ"
    )]
    fn schema_path_is_read_whatever_its_bytes() {
        let dir = tempfile::tempdir().unwrap();
        for name in [&b"sch\xE9ma 100%25.json"[..], &b"caf\xC3\xA9?.json"[..]] {
            let schema_path = dir.path().join(path_from_bytes(name));
            std::fs::write(
                &schema_path,
                r#"{"type": "object", "properties": {"a": {"type": "string"}}}"#,
            )
            .unwrap();
            let schema_file = BString::from(path_to_bytes(&schema_path));

            let validate = |value: PhpMixed| {
                let mut data = indexmap::IndexMap::new();
                data.insert(BString::from("a"), value);
                JsonFile::validate_json_schema(
                    BStr::new("x.json"),
                    &PhpMixed::Object(data),
                    JsonFile::LAX_SCHEMA,
                    Some(schema_file.as_bstr()),
                )
            };

            assert!(validate(PhpMixed::string("text")).unwrap());
            assert!(
                validate(PhpMixed::Int(1))
                    .unwrap_err()
                    .is_instanceof::<JsonValidationException>()
            );
        }
    }

    // Expected values are the output of PHP 8.5.9 running Composer's JsonFile::parseJson().
    #[test]
    fn input_that_is_not_utf8_is_rejected_as_php_rejects_it() {
        let err = JsonFile::parse_json(Some(b"{\"a\": \"\xff\"}"), Some(bstr::BStr::new("x.json")))
            .unwrap_err();
        assert!(err.is_instanceof::<UnexpectedValueException>());
        assert_eq!(
            error_message(&err),
            "\"x.json\" is not UTF-8, could not parse as JSON"
        );

        let err = JsonFile::parse_json(Some(b"{\"a\": 1\xff}"), Some(bstr::BStr::new("x.json")))
            .unwrap_err();
        assert!(err.is_instanceof::<ParsingException>());

        let err = JsonFile::parse_json(Some(b"\xff"), Some(bstr::BStr::new("x.json"))).unwrap_err();
        assert!(err.is_instanceof::<ParsingException>());
    }
}
