//! ref: composer/src/Composer/Util/Http/Response.php sha1:0644338f61bf9a14c9b4b0678b6dd245ffa75c51

use crate::json::JsonFile;
use crate::util::Url;
use bstr::{BStr, BString};
use shirabe_php_shim::{
    Catch as _, PhpMixed, bformat, php_regex, preg_is_match, preg_match, preg_quote,
};
use shirabe_seld_json_lint::{ParsingException, ParsingExceptionDetails};

#[derive(Debug)]
pub struct Response {
    url: BString,
    code: i64,
    headers: Vec<BString>,
    body: Option<Vec<u8>>,
}

impl Response {
    pub fn new(
        url: BString,
        code: Option<i64>,
        headers: Vec<BString>,
        body: Option<Vec<u8>>,
    ) -> Self {
        Self {
            url,
            code: code.unwrap_or(0),
            headers,
            body,
        }
    }

    pub fn get_status_code(&self) -> i64 {
        self.code
    }

    pub fn get_status_message(&self) -> Option<BString> {
        let mut value = None;
        for header in &self.headers {
            if preg_is_match(php_regex!(r"{^HTTP/\S+ \d+}i"), header) {
                // In case of redirects, headers contain the headers of all responses
                // so we can not return directly and need to keep iterating
                value = Some(header.clone());
            }
        }
        value
    }

    pub fn get_headers(&self) -> &Vec<BString> {
        &self.headers
    }

    pub fn get_header(&self, name: &BStr) -> Option<BString> {
        Self::find_header_value(&self.headers, name)
    }

    pub fn get_body(&self) -> Option<&[u8]> {
        self.body.as_deref()
    }

    pub fn decode_json(&self) -> anyhow::Result<PhpMixed> {
        JsonFile::parse_json(self.body.as_deref(), Some(self.url.as_ref())).map_err(|e| {
            if e.is_instanceof::<ParsingException>() {
                // The response body may contain sensitive information, so for safety we do not print it
                // out: JsonLint would otherwise embed a window of the offending bytes into both the
                // exception message and its details, so re-throw with only the URL. Local files are
                // parsed through JsonFile directly and keep their detailed parse errors.
                return ParsingException::new(
                    bformat!(
                        "\"{}\" does not contain valid JSON",
                        Url::sanitize(&self.url)
                    ),
                    ParsingExceptionDetails::default(),
                )
                .into();
            }
            e
        })
    }

    pub fn collect(&mut self) {
        self.url = BString::default();
        self.code = 0;
        self.headers = vec![];
        self.body = None;
    }

    pub fn find_header_value(headers: &[BString], name: &BStr) -> Option<BString> {
        // Regex pattern compatibility:
        // The `regex` crate has no possessive quantifiers. After the original `\s*+`, the value
        // matched by `(.+?)` cannot start with whitespace, which `\S` requires here.
        let pattern = bformat!("{{^{}:\\s*(\\S.*?)\\s*$}}i", preg_quote(name, None));
        let mut value = None;
        for header in headers {
            if let Some(matches) = preg_match(&pattern, header)
                && let Some(s) = matches.get(1)
            {
                value = Some(BString::from(s));
            }
        }
        value
    }

    pub fn into_parts(self) -> (BString, i64, Vec<BString>, Option<Vec<u8>>) {
        (self.url, self.code, self.headers, self.body)
    }
}
