//! ref: composer/src/Composer/FilterList/FilterListApiClient.php sha1:7d9d25f64ff6a3271a58dd13094bb4cbee1c13df

use crate::util::http::Response;
use crate::util::{HttpDownloader, StreamContextOptions};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{PhpMixed, bformat, json_encode};
use shirabe_semver::constraint::AnyConstraint;

#[derive(Debug)]
pub struct FilterListApiClient {
    http_downloader: std::rc::Rc<HttpDownloader>,
}

impl FilterListApiClient {
    pub fn new(http_downloader: std::rc::Rc<HttpDownloader>) -> Self {
        Self { http_downloader }
    }

    /// POST a list of PURLs (and optionally configured list names) to a remote filter list endpoint.
    pub fn post_purls(
        &self,
        url: &BStr,
        package_constraint_map: &IndexMap<BString, AnyConstraint>,
        configured_lists: &[BString],
    ) -> anyhow::Result<Response> {
        let purls: Vec<PhpMixed> = package_constraint_map
            .keys()
            .map(|package_name| PhpMixed::string(bformat!("pkg://composer/{}", package_name)))
            .collect();

        let mut body = IndexMap::new();
        body.insert(BString::from("packages"), PhpMixed::List(purls));
        body.insert(
            BString::from("lists"),
            PhpMixed::List(
                configured_lists
                    .iter()
                    .cloned()
                    .map(PhpMixed::string)
                    .collect(),
            ),
        );

        let mut options = StreamContextOptions::default();
        let http = options.http_mut();
        http.set_method("POST");
        http.cast_header_to_array();
        http.push_header(PhpMixed::string("Content-type: application/json"))?;
        http.set_timeout(10);
        http.set_content(json_encode(&PhpMixed::Array(body))?);

        self.http_downloader.get(url, options)
    }
}
