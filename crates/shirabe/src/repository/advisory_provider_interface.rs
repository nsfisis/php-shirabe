//! ref: composer/src/Composer/Repository/AdvisoryProviderInterface.php sha1:eda6f81cbc5c4b06369c57643aee48cbe2b4ac92

use crate::advisory::AnySecurityAdvisory;
use bstr::BString;
use indexmap::IndexMap;
use shirabe_semver::constraint::AnyConstraint;

#[derive(Debug)]
pub struct SecurityAdvisoryResult {
    pub names_found: Vec<BString>,
    pub advisories: IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>,
}

pub trait AdvisoryProviderInterface {
    fn has_security_advisories(&self) -> anyhow::Result<bool>;

    fn get_security_advisories(
        &self,
        package_constraint_map: IndexMap<BString, AnyConstraint>,
        allow_partial_advisories: bool,
    ) -> anyhow::Result<SecurityAdvisoryResult>;
}
