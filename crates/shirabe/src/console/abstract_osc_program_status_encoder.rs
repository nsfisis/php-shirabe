//! ref: composer/src/Composer/Console/AbstractOscProgramStatusEncoder.php sha1:a4aa8035d61958df937df1a13f38f3ef4c50b89d

use crate::console::ProgramStatus;
use crate::io::ConsoleIO;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{php_regex, preg_replace, substr, trim};
use shirabe_symfony_console::formatter::{OutputFormatter, OutputFormatterInterface as _};

pub trait AbstractOscProgramStatusEncoder: std::fmt::Debug {
    fn get_command(&self) -> &'static BStr;

    fn encode(&self, status: &ProgramStatus) -> BString;

    fn encode_start(&self) -> Option<BString> {
        Some(self.encode(&ProgramStatus::working(None)))
    }

    fn sanitize_message(&self, message: &BStr, max_bytes: Option<usize>) -> BString {
        let message = preg_replace(
            php_regex!(r"{[\x00-\x1f\x7f-\x9f]}u"),
            "",
            ConsoleIO::sanitize(message, false),
        );
        let mut message = OutputFormatter::new(false, IndexMap::new())
            .format(Some(message.as_ref()))
            .expect("the default styles are always defined")
            .unwrap_or_default();

        // Keep the UTF-8 message within the protocol's decoded byte limit.
        if let Some(max_bytes) = max_bytes
            && message.len() > max_bytes
        {
            message = substr(&message, 0, Some(max_bytes as i64));
            message = preg_replace(
                php_regex!(
                    r"{[\xc2-\xdf]$|[\xe0-\xef][\x80-\xbf]{0,1}$|[\xf0-\xf4][\x80-\xbf]{0,2}$}"
                ),
                "",
                &message,
            );
        }

        trim(&message)
    }
}
