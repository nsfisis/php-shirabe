//! ref: composer/src/Composer/Exception/SecurityException.php sha1:566e0ba94c450e1e7840c7bb21ed10c9205aef4f

use bstr::BString;
use shirabe_php_shim::{UnexpectedValueException, impl_php_exception};

#[derive(Debug, Clone)]
pub struct SecurityException(pub UnexpectedValueException);

impl SecurityException {
    #[track_caller]
    pub fn new(message: impl Into<BString>) -> Self {
        Self(UnexpectedValueException::new(message))
    }
}

impl_php_exception!(
    SecurityException,
    0,
    r"Composer\Exception\SecurityException"
);
