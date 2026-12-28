//! ref: composer/vendor/seld/jsonlint/src/Seld/JsonLint/ParsingException.php sha1:1433fd9e1c22309eeb8574e82aa4a264163ba3eb

use bstr::BString;
use shirabe_php_shim::{Exception, impl_php_exception};

#[derive(Debug, Clone, Default)]
pub struct ParsingExceptionLoc {
    pub first_line: i64,
    pub first_column: i64,
    pub last_line: i64,
    pub last_column: i64,
}

#[derive(Debug, Clone)]
pub enum ParsingExceptionToken {
    Name(BString),
    Symbol(i64),
}

#[derive(Debug, Clone, Default)]
pub struct ParsingExceptionDetails {
    pub text: Option<BString>,
    pub token: Option<ParsingExceptionToken>,
    pub line: Option<i64>,
    pub loc: Option<ParsingExceptionLoc>,
    pub expected: Option<Vec<BString>>,
}

#[derive(Debug, Clone)]
pub struct ParsingException {
    inner: Exception,
    details: Box<ParsingExceptionDetails>,
}

impl ParsingException {
    #[track_caller]
    pub fn new(message: impl Into<BString>, details: ParsingExceptionDetails) -> Self {
        Self {
            inner: Exception::new(message),
            details: Box::new(details),
        }
    }

    pub fn get_details(&self) -> &ParsingExceptionDetails {
        &self.details
    }
}

impl_php_exception!(ParsingException, inner, r"Seld\JsonLint\ParsingException");
