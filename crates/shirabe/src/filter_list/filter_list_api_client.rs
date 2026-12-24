//! ref: composer/src/Composer/FilterList/FilterListApiClient.php sha1:e9478cb2e655337476fcd82429331c89f966c82f

use crate::util::http::Response;
use crate::util::{HttpDownloader, StreamContextOptions};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{PhpMixed, bformat, json_encode};
use shirabe_semver::constraint::AnyConstraint;

#[derive(Debug)]
pub struct FilterListApiClient {
    http_downloader: std::rc::Rc<HttpDownloader>,
    options: StreamContextOptions,
}

impl FilterListApiClient {
    /// `options` are the stream context options, e.g. https://www.php.net/manual/en/context.http.php
    pub fn new(
        http_downloader: std::rc::Rc<HttpDownloader>,
        options: StreamContextOptions,
    ) -> Self {
        Self {
            http_downloader,
            options,
        }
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

        let mut options = self.options.clone();
        let http = options.http_mut();
        http.set_method("POST");
        http.cast_header_to_array();
        http.push_header(PhpMixed::string("Content-type: application/json"))?;
        http.set_timeout(10);
        http.set_content(json_encode(&PhpMixed::Array(body))?);
        options.set_idempotent(true);

        self.http_downloader.get(url, options)
    }
}
