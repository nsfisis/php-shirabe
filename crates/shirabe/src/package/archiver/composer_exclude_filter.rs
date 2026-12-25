//! ref: composer/src/Composer/Package/Archiver/ComposerExcludeFilter.php sha1:43fdb55ca6e70b15f416c66fc0ca8db8e893c8d8

use crate::package::archiver::{BaseExcludeFilter, BaseExcludeFilterBase};
use bstr::{BStr, BString};

#[derive(Debug)]
pub struct ComposerExcludeFilter {
    inner: BaseExcludeFilterBase,
}

impl ComposerExcludeFilter {
    pub fn new(source_path: impl Into<std::path::PathBuf>, exclude_rules: Vec<BString>) -> Self {
        let mut inner = BaseExcludeFilterBase::new(source_path.into());
        inner.exclude_patterns = inner.generate_patterns(exclude_rules);
        Self { inner }
    }
}

impl BaseExcludeFilter for ComposerExcludeFilter {
    fn filter(&self, relative_path: &BStr, exclude: bool) -> bool {
        self.inner.filter(relative_path, exclude)
    }
}
