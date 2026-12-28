//! ref: composer/src/Composer/DependencyResolver/SolverBugException.php sha1:258f0748dc9343317c51383d3aae87882147610f

use bstr::BString;
use shirabe_php_shim::{RuntimeException, bformat, impl_php_exception};

#[derive(Debug, Clone)]
pub struct SolverBugException(pub RuntimeException);

impl SolverBugException {
    #[track_caller]
    pub fn new(message: impl Into<BString>) -> Self {
        let full_message = bformat!(
            "{}\nThis exception was most likely caused by a bug in Composer.\nPlease report the command you ran, the exact error you received, and your composer.json on https://github.com/nsfisis/php-shirabe/issues - thank you!\n",
            message.into()
        );
        SolverBugException(RuntimeException::new(full_message))
    }
}

impl_php_exception!(
    SolverBugException,
    0,
    r"Composer\DependencyResolver\SolverBugException"
);
