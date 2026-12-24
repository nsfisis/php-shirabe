//! ref: composer/src/Composer/Console/TerminalStatusPolicy.php sha1:6c22b5d3afc51de8194e961e8d9ec295f5e5df94

use crate::console::{
    AbstractOscProgramStatusEncoder, Osc9ProgressEncoder, Osc7501ProgramStatusEncoder,
};
use crate::util::Platform;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{CmpOp, explode, php_regex, preg_is_match, trim, version_compare};

/// Selects terminal status protocols without reading terminal input.
#[derive(Debug)]
pub struct TerminalStatusPolicy {
    encoders: Vec<Box<dyn AbstractOscProgramStatusEncoder>>,
}

impl TerminalStatusPolicy {
    pub fn new(environment: &IndexMap<BString, BString>) -> Self {
        let protocols = Self::select_protocols(environment);
        let mut encoders: Vec<Box<dyn AbstractOscProgramStatusEncoder>> = vec![];
        // Send rich status last so a mapped progress report cannot overwrite it.
        if protocols.iter().any(|protocol| protocol == "9;4") {
            encoders.push(Box::new(Osc9ProgressEncoder));
        }
        if protocols.iter().any(|protocol| protocol == "7501") {
            encoders.push(Box::new(Osc7501ProgramStatusEncoder));
        }
        Self { encoders }
    }

    pub fn from_environment() -> Self {
        let mut environment = IndexMap::new();
        for name in [
            "COMPOSER_TERMINAL_STATUS",
            "TERM",
            "TERM_PROGRAM",
            "TERM_PROGRAM_VERSION",
            "WT_SESSION",
            "ConEmuANSI",
            "TMUX",
            "STY",
            "SSH_TTY",
            "SSH_CONNECTION",
        ] {
            if let Some(value) = Platform::get_env(name) {
                environment.insert(BString::from(name), value);
            }
        }

        Self::new(&environment)
    }

    pub fn get_encoders(&self) -> &[Box<dyn AbstractOscProgramStatusEncoder>] {
        &self.encoders
    }

    pub fn into_encoders(self) -> Vec<Box<dyn AbstractOscProgramStatusEncoder>> {
        self.encoders
    }

    fn select_protocols(environment: &IndexMap<BString, BString>) -> Vec<BString> {
        let setting = trim(
            environment
                .get(BStr::new("COMPOSER_TERMINAL_STATUS"))
                .map_or(BStr::new("auto"), |setting| setting.as_bstr()),
        );
        if setting.is_empty() || setting == "auto" {
            return if Self::supports_progress(environment) {
                vec!["7501".into(), "9;4".into()]
            } else {
                vec!["7501".into()]
            };
        }
        if setting == "off" {
            return vec![];
        }

        // Unknown values are ignored rather than failing, so e.g. "0" or "false" disable reporting.
        let mut protocols: Vec<BString> = vec![];
        for protocol in explode(",", &setting) {
            let protocol = trim(&protocol);
            if (protocol == "7501" || protocol == "9;4") && !protocols.contains(&protocol) {
                protocols.push(protocol);
            }
        }
        protocols
    }

    fn supports_progress(environment: &IndexMap<BString, BString>) -> bool {
        let get = |name: &BStr| {
            environment
                .get(name)
                .map_or(BStr::new(""), |value| value.as_bstr())
        };
        // Outer terminal identity does not establish support through another terminal.
        for name in ["TMUX", "STY", "SSH_TTY", "SSH_CONNECTION"] {
            if !get(BStr::new(name)).is_empty() {
                return false;
            }
        }
        if preg_is_match(
            php_regex!(r"{^(?:screen|tmux)(?:[-.]|$)}"),
            get(BStr::new("TERM")),
        ) {
            return false;
        }
        if !get(BStr::new("WT_SESSION")).is_empty() || get(BStr::new("ConEmuANSI")) == "ON" {
            return true;
        }

        let minimum_version = match get(BStr::new("TERM_PROGRAM")).as_bytes() {
            b"ghostty" => "1.2.0",
            b"iTerm.app" => "3.6.6",
            _ => return false,
        };
        let version = get(BStr::new("TERM_PROGRAM_VERSION"));

        preg_is_match(php_regex!(r"{^\d+\.\d+\.\d+$}"), version)
            && version_compare(version, minimum_version, CmpOp::Ge)
    }
}
