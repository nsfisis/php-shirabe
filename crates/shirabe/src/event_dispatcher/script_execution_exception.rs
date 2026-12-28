//! ref: composer/src/Composer/EventDispatcher/ScriptExecutionException.php sha1:8740e0adecb9efaa8072645070f1c1f142ac5e00

use bstr::BString;
use shirabe_php_shim::{RuntimeException, impl_php_exception};

/// Thrown when a script running an external process exits with a non-0 status code
#[derive(Debug, Clone)]
pub struct ScriptExecutionException(pub RuntimeException);

impl ScriptExecutionException {
    #[track_caller]
    pub fn new(message: impl Into<BString>, code: i64) -> Self {
        Self(RuntimeException::with_code(message, code))
    }
}

impl_php_exception!(
    ScriptExecutionException,
    0,
    r"Composer\EventDispatcher\ScriptExecutionException"
);
