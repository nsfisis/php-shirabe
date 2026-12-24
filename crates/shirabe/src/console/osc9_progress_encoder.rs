//! ref: composer/src/Composer/Console/Osc9ProgressEncoder.php sha1:f6e3ec423634a88321076bf12bf44af30d725f1a

use crate::console::{AbstractOscProgramStatusEncoder, ProgramStatus};
use bstr::{BStr, BString, ByteSlice as _};
use shirabe_php_shim::bformat;

/// Encodes ConEmu-compatible OSC 9 progress reports.
///
/// See <https://conemu.github.io/en/AnsiEscapeCodes.html#ConEmu_specific_OSC>
#[derive(Debug)]
pub struct Osc9ProgressEncoder;

impl AbstractOscProgramStatusEncoder for Osc9ProgressEncoder {
    fn get_command(&self) -> &'static BStr {
        BStr::new("9;4")
    }

    fn encode_start(&self) -> Option<BString> {
        // Progress and prompts activate the indicator instead of every command starting a spinner.
        None
    }

    fn encode(&self, status: &ProgramStatus) -> BString {
        let progress = status.get_progress();
        match status.get_state().as_bytes() {
            b"working" => {
                progress.map_or_else(|| BString::from("3"), |progress| bformat!("1;{progress}"))
            }
            b"blocked" => {
                progress.map_or_else(|| BString::from("4"), |progress| bformat!("4;{progress}"))
            }
            b"error" => BString::from("2"),
            // Completion and cancellation remove the progress indicator.
            _ => BString::from("0"),
        }
    }
}
