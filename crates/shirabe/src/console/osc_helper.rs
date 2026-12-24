//! ref: composer/src/Composer/Console/OscHelper.php sha1:aeb3de0c55dec5f7037012fd38337ec8cc348543

use bstr::{BStr, BString};
use shirabe_php_shim::{
    InvalidArgumentException, PhpResource, bformat, php_regex, preg_is_match, stream_isatty,
};
use shirabe_symfony_console::helper::{Helper, HelperInterface, HelperSet};
use shirabe_symfony_console::output::{
    ConsoleOutput, ConsoleSectionOutput, OutputInterface, StreamOutput, output_interface,
};

/// Writes Operating System Commands without formatting or adding a newline.
#[derive(Debug, Default)]
pub struct OscHelper {
    inner: Helper,
}

impl OscHelper {
    pub fn write(
        &self,
        output: &dyn OutputInterface,
        command: &BStr,
        payload: &BStr,
    ) -> anyhow::Result<()> {
        if preg_is_match(php_regex!(r"{[\x00-\x1f\x7f-\x9f]}u"), command)
            || preg_is_match(php_regex!(r"{[\x00-\x1f\x7f-\x9f]}u"), payload)
        {
            return Err(InvalidArgumentException::new(BString::from(
                "OSC commands and payloads must not contain control characters.",
            ))
            .into());
        }

        if !self.supports_output(output) {
            return Ok(());
        }

        output.write(
            &[Self::sequence(command, payload)],
            false,
            output_interface::OUTPUT_RAW,
        );

        Ok(())
    }

    pub(crate) fn sequence(command: &BStr, payload: &BStr) -> BString {
        bformat!("\x1b]{command};{payload}\x1b\\")
    }

    pub fn supports_output(&self, output: &dyn OutputInterface) -> bool {
        if !output.is_decorated() || output.get_verbosity() <= output_interface::VERBOSITY_QUIET {
            return false;
        }

        // Forced ANSI decoration does not make a redirected stream a terminal.
        let output = output.as_any();
        let stream = if let Some(output) = output.downcast_ref::<StreamOutput>() {
            output.get_stream()
        } else if let Some(output) = output.downcast_ref::<ConsoleOutput>() {
            output.get_stream()
        } else if let Some(output) = output.downcast_ref::<ConsoleSectionOutput>() {
            output.get_stream()
        } else {
            return true;
        };
        self.is_terminal(stream)
    }

    // PHP falls back to posix_isatty() and fstat() where stream_isatty() is missing.
    fn is_terminal(&self, stream: &PhpResource) -> bool {
        stream_isatty(stream)
    }
}

impl HelperInterface for OscHelper {
    fn set_helper_set(&mut self, helper_set: Option<std::rc::Rc<std::cell::RefCell<HelperSet>>>) {
        self.inner.set_helper_set(helper_set);
    }

    fn get_helper_set(&self) -> Option<std::rc::Rc<std::cell::RefCell<HelperSet>>> {
        self.inner.get_helper_set()
    }

    fn get_name(&self) -> BString {
        "osc".into()
    }
}
