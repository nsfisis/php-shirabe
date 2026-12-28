//! ref: composer/src/Composer/Package/Loader/InvalidPackageException.php sha1:be37904970764b3091d04e97838ad5969a8a12c3

use bstr::BString;
use indexmap::IndexMap;
use shirabe_php_shim::{Exception, PhpMixed, bformat, impl_php_exception, implode};

#[derive(Debug, Clone)]
pub struct InvalidPackageException {
    inner: Exception,
    errors: Vec<BString>,
    warnings: Vec<BString>,
    data: IndexMap<BString, PhpMixed>,
}

impl InvalidPackageException {
    #[track_caller]
    pub fn new(
        errors: Vec<BString>,
        warnings: Vec<BString>,
        data: IndexMap<BString, PhpMixed>,
    ) -> Self {
        let message = bformat!(
            "Invalid package information: \n{}",
            implode(
                "\n",
                &errors
                    .iter()
                    .chain(warnings.iter())
                    .cloned()
                    .collect::<Vec<_>>()
            )
        );
        Self {
            inner: Exception::new(message),
            errors,
            warnings,
            data,
        }
    }

    pub fn get_data(&self) -> &IndexMap<BString, PhpMixed> {
        &self.data
    }

    pub fn get_errors(&self) -> &[BString] {
        &self.errors
    }

    pub fn get_warnings(&self) -> &[BString] {
        &self.warnings
    }
}

impl_php_exception!(
    InvalidPackageException,
    inner,
    r"Composer\Package\Loader\InvalidPackageException"
);
