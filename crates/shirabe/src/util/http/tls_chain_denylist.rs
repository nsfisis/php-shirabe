//! ref: composer/src/Composer/Util/Http/TlsChainDenylist.php sha1:67e264a35e71774fe85d6dcfb49d96cc0d548668

use crate::exception::SecurityException;
use crate::util::Url;
use bstr::{BStr, BString};
use shirabe_ca_bundle::CaBundle;
use shirabe_php_shim::{bformat, parse_url, stripos, strtolower};

/// Rejects TLS connections whose presented chain contains a distrusted (e.g. compromised)
/// intermediate
///
/// The system CA store may still trust the roots above them, so this cannot be left to the cafile
/// alone.
#[derive(Debug)]
pub struct TlsChainDenylist;

impl TlsChainDenylist {
    /// Returns the name of the first distrusted certificate found in the chain. Every entry is the
    /// `Cert` of a certificate in `curl_getinfo($handle, CURLINFO_CERTINFO)`, if it has one.
    pub fn find_distrusted_certificate_in_curl_info(
        cert_info: impl IntoIterator<Item = Option<impl AsRef<[u8]>>>,
    ) -> Option<&'static BStr> {
        CaBundle::find_distrusted_certificate(cert_info.into_iter().flatten()).map(BStr::new)
    }

    /// Returns host:port for https URLs, as that is what curl reuses connections by
    pub fn get_host_key(url: impl AsRef<[u8]>) -> Option<BString> {
        let url = url.as_ref();
        if stripos(url, "https://") != Some(0) {
            return None;
        }

        let parsed = parse_url(url)?;
        let host = parsed.host?;

        Some(bformat!(
            "{}:{}",
            strtolower(host),
            parsed.port.unwrap_or(443)
        ))
    }

    /// Not a TransportException so that callers falling back on transport errors do not swallow it
    ///
    /// `request_sent` tells whether the request (and any credentials in it) already went out before
    /// the chain could be checked.
    pub fn create_exception(
        url: impl AsRef<[u8]>,
        cert_name: impl AsRef<[u8]>,
        request_sent: bool,
    ) -> SecurityException {
        let mut message = bformat!(
            "The TLS certificate chain presented for \"{}\" contains the distrusted certificate \"{}\", this may be a man-in-the-middle attack.",
            Url::sanitize(url),
            BStr::new(&cert_name)
        );
        message.extend_from_slice(if request_sent {
            b" The request was already sent before this could be detected (upgrade to PHP 8.4+ with the curl extension to detect it earlier), if it contained authentication credentials they may have been intercepted by an attacker and should be rotated."
        } else {
            b" The request was aborted before it was sent."
        });

        SecurityException::new(message)
    }
}
