//! ref: composer/src/Composer/Advisory/AuditConfig.php sha1:dcec360c3cbcead4acce95bf4c8ff19f7f4ab2e6

use bstr::BString;

#[derive(Debug, Clone)]
pub struct AuditConfig {
    /// Whether to run audit
    pub audit: bool,
    pub audit_format: BString,
}

impl AuditConfig {
    pub fn new(audit: bool, audit_format: BString) -> Self {
        Self {
            audit,
            audit_format,
        }
    }
}
