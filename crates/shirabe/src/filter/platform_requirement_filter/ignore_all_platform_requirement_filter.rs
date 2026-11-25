//! ref: composer/src/Composer/Filter/PlatformRequirementFilter/IgnoreAllPlatformRequirementFilter.php sha1:96b2dc8767336772bb829d4f33d94e8063d64242

use crate::filter::platform_requirement_filter::PlatformRequirementFilterInterface;
use crate::repository::PlatformRepository;
use bstr::BStr;

#[derive(Debug)]
pub struct IgnoreAllPlatformRequirementFilter;

impl PlatformRequirementFilterInterface for IgnoreAllPlatformRequirementFilter {
    fn is_ignored(&self, req: &BStr) -> anyhow::Result<bool> {
        Ok(PlatformRepository::is_platform_package(req))
    }

    fn is_upper_bound_ignored(&self, req: &BStr) -> anyhow::Result<bool> {
        self.is_ignored(req)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
