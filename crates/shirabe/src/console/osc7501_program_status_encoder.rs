//! ref: composer/src/Composer/Console/Osc7501ProgramStatusEncoder.php sha1:45349f1dac7ddf370042a4c7333fe42697b1c43a

use crate::console::{AbstractOscProgramStatusEncoder, ProgramStatus};
use bstr::{BStr, BString};
use shirabe_php_shim::{PhpMixed, base64_encode, bformat, php_str};

/// Encodes a root record for the OSC 7501 Program Status Protocol.
///
/// See <https://www.superlogical.com/rex/docs/build/program-status>
#[derive(Debug)]
pub struct Osc7501ProgramStatusEncoder;

impl Osc7501ProgramStatusEncoder {
    pub const PROTOCOL: &'static BStr = php_str(b"osc7501");
    pub const KIND_PERMISSION: &'static BStr = php_str(b"permission");
    pub const KIND_QUESTION: &'static BStr = php_str(b"question");
    pub const KIND_AUTH: &'static BStr = php_str(b"auth");

    const VALID_KINDS: &'static [&'static BStr] =
        &[Self::KIND_PERMISSION, Self::KIND_QUESTION, Self::KIND_AUTH];

    fn get_kind(&self, status: &ProgramStatus) -> Option<BString> {
        let PhpMixed::String(kind) = status.get_protocol_option(Self::PROTOCOL, "kind") else {
            return None;
        };
        if status.get_state() != ProgramStatus::STATE_BLOCKED
            || !Self::VALID_KINDS.iter().any(|valid| kind == *valid)
        {
            return None;
        }

        Some(kind)
    }
}

impl AbstractOscProgramStatusEncoder for Osc7501ProgramStatusEncoder {
    fn get_command(&self) -> &'static BStr {
        BStr::new("7501")
    }

    fn encode(&self, status: &ProgramStatus) -> BString {
        let kind = self.get_kind(status);
        let mut payload = bformat!("state={}:app=composer", status.get_state());
        if let Some(progress) = status.get_progress() {
            payload = bformat!("{payload}:progress={progress}");
        }
        if let Some(kind) = kind {
            payload = bformat!("{payload}:kind={kind}");
        }
        if let Some(message) = status.get_message() {
            payload = bformat!(
                "{payload}:msg={}",
                base64_encode(self.sanitize_message(message, Some(2048)))
            );
        }

        payload
    }
}
