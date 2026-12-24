//! ref: composer/src/Composer/Console/ProgramStatus.php sha1:0e0e18181a54bfde2c26dec5242e1ba516e3728e

use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{InvalidArgumentException, PhpMixed, bformat, php_str};

/// The current program state, independent of its terminal representation.
#[derive(Debug, Clone)]
pub struct ProgramStatus {
    state: BString,
    message: Option<BString>,
    protocol_options: IndexMap<BString, IndexMap<BString, PhpMixed>>,
    progress: Option<i64>,
}

impl ProgramStatus {
    pub const STATE_IDLE: &'static BStr = php_str(b"idle");
    pub const STATE_WORKING: &'static BStr = php_str(b"working");
    pub const STATE_DONE: &'static BStr = php_str(b"done");
    pub const STATE_BLOCKED: &'static BStr = php_str(b"blocked");
    pub const STATE_ERROR: &'static BStr = php_str(b"error");
    pub const STATE_CLEAR: &'static BStr = php_str(b"clear");

    const VALID_STATES: &'static [&'static BStr] = &[
        Self::STATE_IDLE,
        Self::STATE_WORKING,
        Self::STATE_DONE,
        Self::STATE_BLOCKED,
        Self::STATE_ERROR,
        Self::STATE_CLEAR,
    ];

    pub fn new(state: impl AsRef<[u8]>, message: Option<BString>) -> anyhow::Result<Self> {
        let state = BString::from(state.as_ref());
        if !Self::VALID_STATES.iter().any(|valid| state == *valid) {
            return Err(InvalidArgumentException::new(bformat!(
                "Unknown program status state: {state}"
            ))
            .into());
        }

        Ok(Self::with_state(&state, message))
    }

    fn with_state(state: impl AsRef<[u8]>, message: Option<BString>) -> Self {
        Self {
            state: BString::from(state.as_ref()),
            message,
            protocol_options: IndexMap::new(),
            progress: None,
        }
    }

    pub fn idle(message: Option<BString>) -> Self {
        Self::with_state(Self::STATE_IDLE, message)
    }

    pub fn working(message: Option<BString>) -> Self {
        Self::with_state(Self::STATE_WORKING, message)
    }

    pub fn done(message: Option<BString>) -> Self {
        Self::with_state(Self::STATE_DONE, message)
    }

    pub fn blocked(message: Option<BString>) -> Self {
        Self::with_state(Self::STATE_BLOCKED, message)
    }

    pub fn error(message: Option<BString>) -> Self {
        Self::with_state(Self::STATE_ERROR, message)
    }

    pub fn clear(message: Option<BString>) -> Self {
        Self::with_state(Self::STATE_CLEAR, message)
    }

    pub fn from_exit_code(exit_code: i64) -> Self {
        // Shell exit codes for SIGHUP, SIGINT, and SIGTERM represent cancellation.
        if [129, 130, 143].contains(&exit_code) {
            return Self::idle(None);
        }

        if exit_code == 0 {
            Self::done(None)
        } else {
            Self::error(None)
        }
    }

    pub fn with_progress(&self, progress: Option<i64>) -> Self {
        let progress = progress.filter(|progress| {
            (0..=100).contains(progress)
                && (self.state == Self::STATE_WORKING || self.state == Self::STATE_BLOCKED)
        });

        let mut status = self.clone();
        status.progress = progress;

        status
    }

    pub fn with_protocol_option(
        &self,
        protocol: impl AsRef<[u8]>,
        name: impl AsRef<[u8]>,
        value: PhpMixed,
    ) -> Self {
        let mut status = self.clone();
        status
            .protocol_options
            .entry(BString::from(protocol.as_ref()))
            .or_default()
            .insert(BString::from(name.as_ref()), value);

        status
    }

    pub fn get_protocol_option(
        &self,
        protocol: impl AsRef<[u8]>,
        name: impl AsRef<[u8]>,
    ) -> PhpMixed {
        self.protocol_options
            .get(BStr::new(&protocol))
            .and_then(|options| options.get(BStr::new(&name)))
            .cloned()
            .unwrap_or(PhpMixed::Null)
    }

    pub fn get_state(&self) -> &BStr {
        self.state.as_ref()
    }

    pub fn get_message(&self) -> Option<&BStr> {
        self.message.as_ref().map(BString::as_ref)
    }

    pub fn get_progress(&self) -> Option<i64> {
        self.progress
    }
}
