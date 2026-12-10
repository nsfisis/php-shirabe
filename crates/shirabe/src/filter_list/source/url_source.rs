//! ref: composer/src/Composer/FilterList/Source/UrlSource.php sha1:8316f0a8e1847b75d5482a3366da4bd14174aa4f

use bstr::BString;

#[derive(Debug, Clone)]
pub struct UrlSource {
    pub list_name: BString,
    pub url: BString,
}

impl UrlSource {
    pub fn new(name: BString, url: BString) -> Self {
        Self {
            list_name: name,
            url,
        }
    }
}
