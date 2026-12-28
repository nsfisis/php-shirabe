//! ref: composer/vendor/symfony/process/Exception/InvalidArgumentException.php sha1:1afc135760927a15f53345e49d763fef6cea2098

use bstr::BString;
use shirabe_php_shim::impl_php_exception;

#[derive(Debug, Clone)]
pub struct InvalidArgumentException {
    inner: shirabe_php_shim::InvalidArgumentException,
}

impl InvalidArgumentException {
    #[track_caller]
    pub fn new(message: impl Into<BString>) -> Self {
        Self {
            inner: shirabe_php_shim::InvalidArgumentException::new(message),
        }
    }
}

impl_php_exception!(
    InvalidArgumentException,
    inner,
    r"Symfony\Component\Process\Exception\InvalidArgumentException"
);
