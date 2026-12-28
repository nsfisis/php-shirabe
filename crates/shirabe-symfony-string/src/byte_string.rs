//! ref: composer/vendor/symfony/string/ByteString.php sha1:cb3e2b07672e990bb8bccff8b657d7cdcf697e6a

use crate::CodePointString;
use crate::exception::InvalidArgumentException;
use bstr::BString;
use shirabe_php_shim::{MbEncoding, bformat, mb_convert_encoding, mb_detect_encoding, utf8_text};

#[derive(Debug, Clone)]
pub struct ByteString {
    string: BString,
}

impl ByteString {
    pub fn new(string: impl AsRef<[u8]>) -> Self {
        Self {
            string: BString::from(string.as_ref()),
        }
    }

    /// PHP reads a null `$fromEncoding` as Windows-1252 when the string is not valid UTF-8. No caller
    /// passes null, so the encoding is required here.
    pub fn to_code_point_string(
        &self,
        from_encoding: MbEncoding,
    ) -> Result<CodePointString, InvalidArgumentException> {
        if from_encoding == MbEncoding::Utf8
            && let Some(string) = utf8_text(&self.string)
        {
            return Ok(CodePointString {
                string: string.to_owned(),
            });
        }

        let valid_encoding =
            mb_detect_encoding(&self.string, Some(vec![from_encoding]), true).is_some();
        if !valid_encoding {
            return Err(InvalidArgumentException::new(bformat!(
                "Invalid \"{}\" string.",
                from_encoding.name()
            )));
        }

        let converted = mb_convert_encoding(&self.string, MbEncoding::Utf8, from_encoding);
        Ok(CodePointString {
            string: utf8_text(&converted)
                .expect("mb_convert_encoding() to UTF-8 yields valid UTF-8")
                .to_owned(),
        })
    }
}
