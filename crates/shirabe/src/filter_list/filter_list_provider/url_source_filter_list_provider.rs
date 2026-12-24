//! ref: composer/src/Composer/FilterList/FilterListProvider/UrlSourceFilterListProvider.php sha1:f6e38616a251af12a72c80e8d97be2b05645cdc6

use crate::filter_list::source::UrlSource;
use crate::filter_list::{FilterListApiClient, FilterListEntry, FilterListEntryBuilder};
use crate::repository::FilterListProviderInterface;
use crate::util::{HttpDownloader, StreamContextOptions};
use bstr::BString;
use indexmap::IndexMap;
use shirabe_php_shim::PhpMixed;
use shirabe_semver::constraint::AnyConstraint;

#[derive(Debug)]
pub struct UrlSourceFilterListProvider {
    api_client: FilterListApiClient,
    entry_builder: FilterListEntryBuilder,
    source: UrlSource,
}

impl UrlSourceFilterListProvider {
    pub fn new(http_downloader: std::rc::Rc<HttpDownloader>, source: UrlSource) -> Self {
        Self {
            api_client: FilterListApiClient::new(http_downloader, StreamContextOptions::default()),
            entry_builder: FilterListEntryBuilder::new(None),
            source,
        }
    }
}

impl FilterListProviderInterface for UrlSourceFilterListProvider {
    fn has_filter(&self) -> anyhow::Result<bool> {
        Ok(true)
    }

    fn get_filter(
        &self,
        package_constraint_map: &IndexMap<BString, AnyConstraint>,
        _configured_lists: &[BString],
    ) -> anyhow::Result<IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>> {
        let response = self.api_client.post_purls(
            self.source.url.as_ref(),
            package_constraint_map,
            std::slice::from_ref(&self.source.list_name),
        )?;

        let decoded = response.decode_json()?;
        let entries = match decoded.get("filter") {
            Some(filter @ (PhpMixed::List(_) | PhpMixed::Array(_))) => filter.clone(),
            _ => PhpMixed::List(Vec::new()),
        };

        // The remote returns a flat list of entries; this provider is bound to a single list name.
        let mut raw_by_list = IndexMap::new();
        raw_by_list.insert(self.source.list_name.clone(), entries);

        self.entry_builder
            .build(&PhpMixed::Array(raw_by_list), package_constraint_map, None)
    }

    fn get_filter_lists(&self) -> anyhow::Result<Vec<BString>> {
        Ok(vec![self.source.list_name.clone()])
    }
}
