//! ref: composer/src/Composer/Repository/FilterListProviderInterface.php sha1:0ba349222c140b84c554389fad833654c7ea4a9b

use crate::filter_list::FilterListEntry;
use bstr::BString;
use indexmap::IndexMap;
use shirabe_semver::constraint::AnyConstraint;

/// Repositories that allow fetching filter list data
pub trait FilterListProviderInterface {
    fn has_filter(&self) -> anyhow::Result<bool>;

    /// `$configuredLists`: list names the caller is interested in. Providers may use this to skip
    /// work for lists outside this set.
    ///
    /// Returns the `filter` entry of PHP's `array{filter: array<string, list<FilterListEntry>>}`.
    fn get_filter(
        &self,
        package_constraint_map: &IndexMap<BString, AnyConstraint>,
        configured_lists: &[BString],
    ) -> anyhow::Result<IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>>;

    fn get_filter_lists(&self) -> anyhow::Result<Vec<BString>>;
}
