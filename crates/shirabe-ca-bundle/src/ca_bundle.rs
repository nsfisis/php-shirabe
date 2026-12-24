//! ref: composer/vendor/composer/ca-bundle/src/CaBundle.php sha1:92ad546e5ab4e5c9d1894783733902a30814c3af

use shirabe_php_shim::{PHP_SERVER, base64_decode_strict, getenv, hash, strpos};

/// Hex-encoded SHA-256 of the SubjectPublicKeyInfo of certificates which must not be trusted even
/// though a trusted root may have signed them, and their name.
const DISTRUSTED_SPKI_SHA256: &[(&[u8], &[u8])] = &[
    // eMudhra intermediates with compromised keys, revoked 2026-10-18 (cross-signed by Sectigo's AAA Certificate Services)
    (
        b"e0254c7fcdc265e2f0f8a428dabb75ab4ae039b4872d62f5ee57f0877d5a8a41",
        b"EM EV TLS CA - G3B",
    ),
    (
        b"43bffa19d6ef651451f6841e019931e96f6f2eaeff28ab4b6f1ce4576de2717b",
        b"EM OV TLS CA - G3B",
    ),
    (
        b"ebed6475c2c2d80fcb199f3fe8dd6e6b3ce60b77eb15d4e42c3dec0c6f5b5105",
        b"EM DV TLS CA - G3B",
    ),
    (
        b"5c0660a2b164910d8ff589c18e14552e9e0ec237dcefe2cb736d41a4811f81a0",
        b"EM EV TLS CA - G3C",
    ),
    (
        b"63ecefee431d49523bc1136c4e72d0206a477086caf606cd5cf025686c109cf8",
        b"EM OV TLS CA - G3C",
    ),
    (
        b"49dd353dc2b919a3770645117d0e60c16115e7d1bc259eefe734b00ea434fe5f",
        b"EM DV TLS CA - G3C",
    ),
    (
        b"ec4ffa1ad0ac88081314b7aaffef6a91f97cd57291bb5ba686c5415f5eb4f6b6",
        b"EM OV CS CA - G3B",
    ),
    (
        b"92c063d67e8f14db71d288e11266ffdaf69cbf115f7bab14f3bc2f68d25e0e30",
        b"EM OV CS CA - G3C",
    ),
];

#[derive(Debug)]
pub struct CaBundle;

impl CaBundle {
    // TODO(plugin): unused for now; kept for API parity.
    // TODO(http): The original inspects the linked OpenSSL version to decide
    // whether openssl_x509_parse can be called safely. Certificate handling is
    // slated to move to reqwest, so this dummy always reports safe.
    pub fn is_openssl_parse_safe() -> bool {
        true
    }

    // The original `$logger` parameter (PSR LoggerInterface) is replaced by a
    // `()` placeholder: CaBundle is expected to be subsumed by a Rust TLS
    // library and removed, so it does not need a real logger.
    //
    // TODO(http): Dummy stand-in until HTTP handling moves to reqwest, which
    // discovers the system CA bundle itself. This probes the SSL_CERT_FILE /
    // SSL_CERT_DIR environment variables and the common distribution CA
    // locations, returning the first that exists. Unlike the original it does
    // not consult OpenSSL's default cert locations, does not validate the
    // candidate before returning it, and has no bundled cacert.pem fallback.
    pub fn get_system_ca_root_bundle_path(_logger: ()) -> std::path::PathBuf {
        if let Some(file) = Self::get_env_variable("SSL_CERT_FILE")
            && std::path::Path::new(&file).is_file()
        {
            return file.into();
        }

        let ca_file_paths = &[
            std::path::Path::new("/etc/pki/tls/certs/ca-bundle.crt"),
            std::path::Path::new("/etc/ssl/certs/ca-certificates.crt"),
            std::path::Path::new("/etc/ssl/ca-bundle.pem"),
            std::path::Path::new("/usr/local/share/certs/ca-root-nss.crt"),
            std::path::Path::new("/usr/ssl/certs/ca-bundle.crt"),
            std::path::Path::new("/opt/local/share/curl/curl-ca-bundle.crt"),
            std::path::Path::new("/usr/local/share/curl/curl-ca-bundle.crt"),
            std::path::Path::new("/usr/share/ssl/certs/ca-bundle.crt"),
            std::path::Path::new("/etc/ssl/cert.pem"),
            std::path::Path::new("/usr/local/etc/ssl/cert.pem"),
            std::path::Path::new("/usr/local/etc/openssl/cert.pem"),
            std::path::Path::new("/usr/local/etc/openssl@1.1/cert.pem"),
        ];
        for path in ca_file_paths {
            if path.is_file() {
                return path.into();
            }
        }

        if let Some(dir) = Self::get_env_variable("SSL_CERT_DIR")
            && std::path::Path::new(&dir).is_dir()
        {
            return dir.into();
        }

        let ca_dir_paths = &[
            std::path::Path::new("/etc/pki/tls/certs"),
            std::path::Path::new("/etc/ssl/certs"),
        ];
        for path in ca_dir_paths {
            if path.is_dir() {
                return path.into();
            }
        }

        std::path::PathBuf::new()
    }

    fn get_env_variable(name: impl AsRef<std::ffi::OsStr>) -> Option<std::ffi::OsString> {
        let name = name.as_ref();
        let value = PHP_SERVER.lock().unwrap().get(name);
        value.or_else(|| getenv(name))
    }

    // TODO(http): Dummy stand-in until reqwest validates certificates itself.
    // The original parses the file with OpenSSL and rejects malformed or expired
    // bundles; here we only require the file to exist and be non-empty.
    pub fn validate_ca_file(ca_file: impl AsRef<std::path::Path>, _logger: ()) -> bool {
        std::fs::read(ca_file.as_ref())
            .map(|c| !c.is_empty())
            .unwrap_or(false)
    }

    /// Returns the name of the first distrusted certificate found in the given chain, if any.
    /// Every entry holds one or more PEM encoded certificates.
    pub fn find_distrusted_certificate(
        chain: impl IntoIterator<Item = impl AsRef<[u8]>>,
    ) -> Option<&'static [u8]> {
        for cert in chain {
            for der in Self::pem_to_der(cert.as_ref()) {
                if let Some(spki) = Self::extract_spki(&der) {
                    let hash = hash("sha256", spki);
                    if let Some((_, name)) = DISTRUSTED_SPKI_SHA256
                        .iter()
                        .find(|(distrusted, _)| hash == *distrusted)
                    {
                        return Some(name);
                    }
                }
            }
        }

        None
    }

    fn pem_to_der(pem: &[u8]) -> Vec<Vec<u8>> {
        const BEGIN: &[u8] = b"-----BEGIN CERTIFICATE-----";
        const END: &[u8] = b"-----END CERTIFICATE-----";

        let mut ders = Vec::new();
        let mut rest = pem;
        while let Some(start) = strpos(rest, BEGIN) {
            rest = &rest[start + BEGIN.len()..];
            let Some(end) = strpos(rest, END) else {
                break;
            };

            if let Some(der) = base64_decode_strict(&rest[..end]) {
                ders.push(der);
            }
            rest = &rest[end + END.len()..];
        }

        ders
    }

    /// Walks the DER structure by hand
    ///
    /// Certificate ::= SEQUENCE { tbsCertificate SEQUENCE { \[0\] version OPTIONAL, serialNumber, signature, issuer, validity, subject, subjectPublicKeyInfo, ... }, ... }
    fn extract_spki(der: &[u8]) -> Option<&[u8]> {
        let mut offset = 0;
        // enter Certificate and tbsCertificate
        for _ in 0..2 {
            if !Self::is_sequence_at(der, offset) {
                return None;
            }
            Self::read_der_header(der, &mut offset)?;
        }

        let fields_to_skip = if der.get(offset) == Some(&0xA0) { 6 } else { 5 };
        for _ in 0..fields_to_skip {
            let length = Self::read_der_header(der, &mut offset)?;
            offset += length;
        }

        let start = offset;
        if !Self::is_sequence_at(der, offset) {
            return None;
        }
        let length = Self::read_der_header(der, &mut offset)?;

        Some(&der[start..offset + length])
    }

    fn is_sequence_at(der: &[u8], offset: usize) -> bool {
        der.get(offset) == Some(&0x30)
    }

    /// Reads the tag and length at `offset`, moving `offset` to the start of the contents
    fn read_der_header(der: &[u8], offset: &mut usize) -> Option<usize> {
        let first_length_byte = usize::from(*der.get(*offset + 1)?);
        // high tag numbers (multi-byte tags) do not occur in the fields we walk
        if der[*offset] & 0x1F == 0x1F {
            return None;
        }

        *offset += 2;
        let mut length = first_length_byte;
        if length & 0x80 != 0 {
            // max 3 length bytes (16MB)
            let bytes = length & 0x7F;
            if bytes == 0 || bytes > 3 {
                return None;
            }
            length = 0;
            for byte in der.get(*offset..*offset + bytes)? {
                length = (length << 8) | usize::from(*byte);
            }
            *offset += bytes;
        }

        (*offset + length <= der.len()).then_some(length)
    }
}
