//! ref: composer/vendor/composer/semver/src/CompilingMatcher.php sha1:01b41e3d4c4e35f5f5c249a8c4adc44e61e4f3fd

use crate::constraint::{AnyConstraint, SimpleConstraint};
use shirabe_php_shim::CmpOp;

/// Composer compiles each constraint into a PHP closure with eval() and caches the closures and
/// their results by the string form of the constraint. Here the constraint is matched directly,
/// which takes less time than looking the result up in such a cache, so there is nothing to
/// clear either: `clear()` is not ported.
pub struct CompilingMatcher;

impl CompilingMatcher {
    pub fn r#match(constraint: &AnyConstraint, operator: CmpOp, version: impl AsRef<[u8]>) -> bool {
        constraint.matches(&SimpleConstraint::new(operator.as_str(), version.as_ref(), None).into())
    }
}
