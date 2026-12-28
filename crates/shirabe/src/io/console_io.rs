//! ref: composer/src/Composer/IO/ConsoleIO.php sha1:bed09a9612647e5ba04bd84fd72378417debf20a

use crate::config::Config;
use crate::console::{
    AbstractOscProgramStatusEncoder, Osc7501ProgramStatusEncoder, OscHelper, ProgramStatus,
    TerminalStatusPolicy,
};
use crate::io::{BaseIO, BufferIO, IOInterface, io_interface};
use crate::question::StrictConfirmationQuestion;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    DATE_RFC3339_EXTENDED, MbEncoding, PhpMixed, PhpProp, bformat, canonical_int_key,
    date_format_to_strftime, date_time_immutable_now, display_to_bytes, error_message,
    impl_php_class, mb_check_encoding, mb_convert_encoding, microtime, php_regex, preg_replace,
    str_repeat, strip_tags, strlen,
};
use shirabe_symfony_console::helper::{HelperSet, ProgressBar, QuestionHelperInterface, Table};
use shirabe_symfony_console::input::{InputInterface, InputValue};
use shirabe_symfony_console::output::{
    ConsoleOutput, ConsoleOutputInterface, OutputInterface, output_interface,
};
use shirabe_symfony_console::question::{ChoiceQuestion, Question, QuestionInterface};

/// The Input/Output helper.
#[derive(Debug)]
pub struct ConsoleIO {
    authentications: PhpProp<
        std::rc::Rc<
            indexmap::IndexMap<
                bstr::BString,
                indexmap::IndexMap<bstr::BString, Option<bstr::BString>>,
            >,
        >,
    >,

    pub(crate) input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
    pub(crate) output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,

    pub(crate) helper_set: std::rc::Rc<std::cell::RefCell<HelperSet>>,

    last_message: PhpProp<BString>,
    last_message_err: PhpProp<BString>,

    send_timestamps: PhpProp<Option<BString>>,
    program_status: PhpProp<Option<ProgramStatus>>,
    program_status_encoders: Vec<Box<dyn AbstractOscProgramStatusEncoder>>,
    start_time: PhpProp<Option<f64>>,
    verbosity_map: IndexMap<i64, i64>,
}

impl ConsoleIO {
    pub fn new(
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
        helper_set: std::rc::Rc<std::cell::RefCell<HelperSet>>,
    ) -> Self {
        if !helper_set.borrow().has(BStr::new("osc")) {
            HelperSet::set(
                &helper_set,
                std::rc::Rc::new(std::cell::RefCell::new(OscHelper::default())),
                None,
            );
        }
        let mut verbosity_map = IndexMap::new();
        verbosity_map.insert(io_interface::QUIET, output_interface::VERBOSITY_QUIET);
        verbosity_map.insert(io_interface::NORMAL, output_interface::VERBOSITY_NORMAL);
        verbosity_map.insert(io_interface::VERBOSE, output_interface::VERBOSITY_VERBOSE);
        verbosity_map.insert(
            io_interface::VERY_VERBOSE,
            output_interface::VERBOSITY_VERY_VERBOSE,
        );
        verbosity_map.insert(io_interface::DEBUG, output_interface::VERBOSITY_DEBUG);
        Self {
            authentications: PhpProp::default(),
            input,
            output,
            helper_set,
            last_message: PhpProp::default(),
            last_message_err: PhpProp::default(),
            send_timestamps: PhpProp::new(None),
            program_status: PhpProp::new(None),
            program_status_encoders: TerminalStatusPolicy::from_environment().into_encoders(),
            start_time: PhpProp::new(None),
            verbosity_map,
        }
    }

    /// PHP's `$io instanceof ConsoleIO`. `BufferIO` extends `ConsoleIO` in PHP but is modeled as
    /// composition here.
    pub fn from_io(io: &dyn IOInterface) -> Option<&ConsoleIO> {
        let io = io.as_any();
        io.downcast_ref::<ConsoleIO>()
            .or_else(|| io.downcast_ref::<BufferIO>().map(|io| &io.inner))
    }

    fn osc_helper(&self) -> std::rc::Rc<std::cell::RefCell<OscHelper>> {
        self.helper_set.borrow().get_typed(BStr::new("osc"))
    }

    /// Sends a terminal command to stderr without changing normal message output.
    pub fn write_osc(&self, command: &BStr, payload: &BStr) -> anyhow::Result<()> {
        self.osc_helper()
            .borrow()
            .write(&*self.get_error_output().borrow(), command, payload)
    }

    pub fn is_program_status_enabled(&self) -> bool {
        !self.program_status_encoders.is_empty()
            && self
                .osc_helper()
                .borrow()
                .supports_output(&*self.get_error_output().borrow())
    }

    pub fn start_program_status(&self) {
        self.program_status.set(Some(ProgramStatus::working(None)));
        for encoder in &self.program_status_encoders {
            if let Some(payload) = encoder.encode_start() {
                self.write_encoded_status(&**encoder, &payload);
            }
        }
    }

    pub fn write_program_status(&self, status: ProgramStatus) {
        self.program_status.set(Some(status.clone()));
        for encoder in &self.program_status_encoders {
            self.write_encoded_status(&**encoder, &encoder.encode(&status));
        }
    }

    fn write_encoded_status(
        &self,
        encoder: &dyn AbstractOscProgramStatusEncoder,
        payload: &BString,
    ) {
        self.write_osc(encoder.get_command(), payload.as_bstr())
            .expect("the encoders do not produce control characters");
    }

    /// What `write_program_status` writes for `status`, for a signal handler to write.
    pub(crate) fn encode_program_status(&self, status: &ProgramStatus) -> BString {
        BString::from(
            self.program_status_encoders
                .iter()
                .map(|encoder| {
                    OscHelper::sequence(encoder.get_command(), encoder.encode(status).as_bstr())
                })
                .collect::<Vec<_>>()
                .concat(),
        )
    }

    pub fn write_progress(&self, progress: Option<i64>) {
        let status = self
            .program_status
            .cloned()
            .unwrap_or_else(|| ProgramStatus::working(None));
        self.write_program_status(status.with_progress(progress));
    }

    pub fn enable_debugging(&self, start_time: f64) {
        self.start_time.set(Some(start_time));
    }

    pub fn enable_timestamps(&self, format: Option<&BStr>) {
        self.send_timestamps
            .set(Some(format.unwrap_or(DATE_RFC3339_EXTENDED).to_owned()));
    }

    fn do_write(&self, messages: &BStr, newline: bool, stderr: bool, verbosity: i64, raw: bool) {
        let mut sf_verbosity = *self.verbosity_map.get(&verbosity).unwrap_or(&0);
        if sf_verbosity > self.output.borrow().get_verbosity() {
            return;
        }

        if raw {
            sf_verbosity |= output_interface::OUTPUT_RAW;
        }

        let messages = if let Some(start_time) = self.start_time.cloned() {
            let memory_usage = match shirabe_php_rpc::memory_get_usage(false) {
                Ok(memory_usage) => display_to_bytes(format_args!(
                    "{:.1}MiB",
                    (memory_usage as f64) / 1024.0 / 1024.0
                )),
                Err(_) => BString::from("<unknown>"),
            };
            let time_spent = microtime() - start_time;
            bformat!(
                "[{memory_usage}{}{messages}",
                display_to_bytes(format_args!("/{:.2}s] ", time_spent))
            )
        } else {
            BString::from(messages)
        };

        let messages = if let Some(send_timestamps) = self.send_timestamps.cloned() {
            // TODO(php-semantics): DateTime::format() is rendered through date_format_to_strftime(),
            // which supports only a fixed set of formats and panics on any other.
            bformat!(
                "[{}] {messages}",
                display_to_bytes(
                    date_time_immutable_now().format(date_format_to_strftime(&send_timestamps))
                )
            )
        } else {
            messages
        };

        let error_output = if stderr {
            let output = self.output.borrow();
            (*output)
                .as_any()
                .downcast_ref::<ConsoleOutput>()
                .map(|console_output| console_output.get_error_output())
        } else {
            None
        };
        if let Some(error_output) = error_output {
            error_output
                .borrow()
                .write(std::slice::from_ref(&messages), newline, sf_verbosity);
            self.last_message_err.set(messages);

            return;
        }

        self.output
            .borrow()
            .write(std::slice::from_ref(&messages), newline, sf_verbosity);
        self.last_message.set(messages);
    }

    fn do_overwrite(
        &self,
        messages: &BStr,
        newline: bool,
        size: Option<i64>,
        stderr: bool,
        verbosity: i64,
    ) {
        let decorated = if stderr {
            self.get_error_output().borrow().is_decorated()
        } else {
            self.output.borrow().is_decorated()
        };

        // backspaces corrupt non-decorated output, so write a plain line instead
        if !decorated {
            if !messages.is_empty() {
                self.do_write(messages, true, stderr, verbosity, false);
            }
            if stderr {
                self.last_message_err.set(BString::from(messages));
            } else {
                self.last_message.set(BString::from(messages));
            }

            return;
        }

        // since overwrite is supposed to overwrite last message...
        let size = size.unwrap_or_else(|| {
            // removing possible formatting of lastMessage with strip_tags
            let last = if stderr {
                self.last_message_err.cloned()
            } else {
                self.last_message.cloned()
            };
            strlen(strip_tags(&last))
        });
        // ...let's fill its length with backspaces
        self.do_write(
            str_repeat("\x08", size as usize).as_bstr(),
            false,
            stderr,
            verbosity,
            false,
        );

        // write the new message
        self.do_write(messages, false, stderr, verbosity, false);

        // In cmd.exe on Win8.1 (possibly 10?), the line can not be cleared, so we need to
        // track the length of previous output and fill it with spaces to make sure the line is cleared.
        // See https://github.com/composer/composer/pull/5836 for more details
        let fill = size - strlen(strip_tags(messages));
        if fill > 0 {
            // whitespace whatever has left
            self.do_write(
                str_repeat(" ", fill as usize).as_bstr(),
                false,
                stderr,
                verbosity,
                false,
            );
            // move the cursor back
            self.do_write(
                str_repeat("\x08", fill as usize).as_bstr(),
                false,
                stderr,
                verbosity,
                false,
            );
        }

        if newline {
            self.do_write("".into(), true, stderr, verbosity, false);
        }

        if stderr {
            self.last_message_err.set(BString::from(messages));
        } else {
            self.last_message.set(BString::from(messages));
        }
    }

    pub fn get_progress_bar(&self, max: i64) -> ProgressBar {
        ProgressBar::new(self.get_error_output(), max, 1.0 / 25.0)
    }

    pub fn get_table(&self) -> Table {
        Table::new(self.output.clone())
    }

    fn get_error_output(&self) -> std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> {
        let output = self.output.borrow();
        let error_output = (*output)
            .as_any()
            .downcast_ref::<ConsoleOutput>()
            .map(|console_output| console_output.get_error_output());
        drop(output);
        if let Some(error_output) = error_output {
            return error_output;
        }

        self.output.clone()
    }

    /// Sanitize string to remove control characters
    ///
    /// If $allowNewlines is true, \x0A (\n) and \x0D\x0A (\r\n) are let through. Single \r are still sanitized away to prevent overwriting whole lines.
    ///
    /// All other control chars (except NULL bytes) as well as ANSI escape sequences are removed.
    ///
    /// Invalid unicode sequences are turned into question marks.
    pub fn sanitize(messages: impl AsRef<[u8]>, allow_newlines: bool) -> BString {
        // Match ANSI escape sequences:
        // - CSI (Control Sequence Introducer): ESC [ params intermediate final
        // - OSC (Operating System Command): ESC ] ... ESC \ or BEL
        // - Other ESC sequences: ESC followed by any character, or a lone ESC before a line break/end of string
        //
        // A backslash escaping a < or > (see OutputFormatter::escape) is never consumed
        //
        // Regex pattern compatibility:
        // PCRE keeps such a backslash with `\\(?![<>])`, and a CRLF pair with `\r(?!\n)`. The regex
        // crate has no lookahead, so the text to keep is captured by an alternative of its own, put
        // before the one which removes it, and re-emitted by the replacement. `<`, `>`, `\n` and the
        // params of a CSI sequence never start a match, so consuming them hides nothing.
        let pattern = if allow_newlines {
            php_regex!(
                r"{\x1B\[([\x30-\x3F]*[\x20-\x2F]*\\[<>])|\x1B\[[\x30-\x3F]*[\x20-\x2F]*[\x40-\x7E]|\x1B\].*?(?:\x1B(\\[<>])|\x1B\\|\x07)|\x1B(\\[<>])|\x1B[^\r\n]?|[\x01-\x09\x0B\x0C\x0E-\x1A\x1C-\x1F\x7F\x{80}-\x{9F}]|(\r\n)|\r}u"
            )
        } else {
            php_regex!(
                r"{\x1B\[([\x30-\x3F]*[\x20-\x2F]*\\[<>])|\x1B\[[\x30-\x3F]*[\x20-\x2F]*[\x40-\x7E]|\x1B\].*?(?:\x1B(\\[<>])|\x1B\\|\x07)|\x1B(\\[<>])|\x1B[^\r\n]?|[\x01-\x1A\x1C-\x1F\x7F\x{80}-\x{9F}]}u"
            )
        };
        let messages = Self::ensure_valid_utf8(messages.as_ref());

        preg_replace(pattern, "$1$2$3$4", &messages)
    }

    /// Ensures a string is valid UTF-8, replacing invalid byte sequences with '?'
    fn ensure_valid_utf8(string: &[u8]) -> BString {
        // Quick check: if string is already valid UTF-8, return as-is
        if mb_check_encoding(string, MbEncoding::Utf8) {
            return BString::from(string);
        }

        // Use mb_convert_encoding to replace invalid sequences with '?'
        // This makes it visible when data quality issues occur
        mb_convert_encoding(string, MbEncoding::Utf8, MbEncoding::Utf8)
    }

    /// PHP: `is_string($default) ? self::sanitize($default) : $default`.
    fn sanitize_default(default: InputValue) -> InputValue {
        match default {
            InputValue::String(default) => InputValue::String(Self::sanitize(default, true)),
            other => other,
        }
    }

    /// Delegates to `QuestionHelper::ask`.
    ///
    /// PHP: `$helper->ask($this->input, $this->getErrorOutput(), $question)`.
    /// `QuestionHelper::ask` surfaces PHP exceptions; ConsoleIO does not catch them, they
    /// propagate to the caller. The double `Result` is flattened: the inner
    /// `MissingInputException` is wrapped with its concrete type preserved so that
    /// `Application`'s `instanceof ExceptionInterface` downcast still recognizes it.
    fn ask_question(
        &self,
        question: &impl QuestionInterface,
        osc7501_kind: &BStr,
    ) -> anyhow::Result<InputValue> {
        if !self.is_interactive() {
            return self.ask_question_helper(question);
        }

        let previous_status = self
            .program_status
            .cloned()
            .unwrap_or_else(|| ProgramStatus::working(None));
        let status = ProgramStatus::blocked(Some(question.get_question().to_owned()))
            .with_protocol_option(
                Osc7501ProgramStatusEncoder::PROTOCOL,
                "kind",
                PhpMixed::string(osc7501_kind),
            );
        self.write_program_status(status);
        let result = self.ask_question_helper(question);
        self.write_program_status(previous_status);
        result
    }

    fn ask_question_helper(&self, question: &impl QuestionInterface) -> anyhow::Result<InputValue> {
        let error_output = self.get_error_output();
        let question_helper = self.helper_set.borrow().get_question();
        let mut question_helper = question_helper.borrow_mut();
        let mut input = self.input.borrow_mut();
        question_helper
            .ask(&mut *input, error_output, question)?
            .map_err(anyhow::Error::from)
    }
}

impl_php_class!(ConsoleIO, r"Composer\IO\ConsoleIO");

impl IOInterface for ConsoleIO {
    fn is_interactive(&self) -> bool {
        self.input.borrow().is_interactive()
    }

    fn is_verbose(&self) -> bool {
        self.output.borrow().is_verbose()
    }

    fn is_very_verbose(&self) -> bool {
        self.output.borrow().is_very_verbose()
    }

    fn is_debug(&self) -> bool {
        self.output.borrow().is_debug()
    }

    fn is_decorated(&self) -> bool {
        self.output.borrow().is_decorated()
    }

    fn write_bytes(&self, message: &bstr::BStr, newline: bool, verbosity: i64) {
        let message = Self::sanitize(message, true);

        self.do_write(message.as_bstr(), newline, false, verbosity, false);
    }

    fn write_error_bytes(&self, message: &bstr::BStr, newline: bool, verbosity: i64) {
        let message = Self::sanitize(message, true);

        self.do_write(message.as_bstr(), newline, true, verbosity, false);
    }

    fn write_raw_bytes(&self, message: &bstr::BStr, newline: bool, verbosity: i64) {
        self.do_write(message, newline, false, verbosity, true);
    }

    fn write_error_raw_bytes(&self, message: &bstr::BStr, newline: bool, verbosity: i64) {
        self.do_write(message, newline, true, verbosity, true);
    }

    fn overwrite_bytes(
        &self,
        message: &bstr::BStr,
        newline: bool,
        size: Option<i64>,
        verbosity: i64,
    ) {
        let message = Self::sanitize(message, true);

        self.do_overwrite(message.as_bstr(), newline, size, false, verbosity);
    }

    fn overwrite_error_bytes(
        &self,
        message: &bstr::BStr,
        newline: bool,
        size: Option<i64>,
        verbosity: i64,
    ) {
        let message = Self::sanitize(message, true);

        self.do_overwrite(message.as_bstr(), newline, size, true, verbosity);
    }

    fn ask_bytes(&self, question: &bstr::BStr, default: InputValue) -> anyhow::Result<InputValue> {
        let question = Question::new(
            Self::sanitize(question, true),
            Self::sanitize_default(default),
        );

        self.ask_question(&question, Osc7501ProgramStatusEncoder::KIND_QUESTION)
    }

    fn ask_confirmation_bytes(&self, question: &bstr::BStr, default: bool) -> anyhow::Result<bool> {
        let sanitized = Self::sanitize(question, true);
        let question = StrictConfirmationQuestion::new(
            sanitized,
            default,
            BString::from("/^y(?:es)?$/i"),
            BString::from("/^no?$/i"),
        );

        let result = self.ask_question(&question, Osc7501ProgramStatusEncoder::KIND_PERMISSION)?;
        Ok(result
            .as_bool()
            .expect("the StrictConfirmationQuestion validator only lets a bool through"))
    }

    fn ask_and_validate_bytes(
        &self,
        question: &bstr::BStr,
        validator: Box<dyn Fn(InputValue) -> anyhow::Result<InputValue>>,
        attempts: Option<i64>,
        default: InputValue,
    ) -> anyhow::Result<InputValue> {
        let mut question = Question::new(
            Self::sanitize(question, true),
            Self::sanitize_default(default),
        );
        // QuestionHelper retries on the InvalidArgumentException the Question validator returns,
        // as PHP retries on any `\Exception`.
        question.set_validator(Some(Box::new(move |answer: InputValue| {
            validator(answer).map_err(|e| {
                shirabe_symfony_console::exception::InvalidArgumentException::new(error_message(&e))
            })
        })));
        question.set_max_attempts(attempts)?;

        self.ask_question(&question, Osc7501ProgramStatusEncoder::KIND_QUESTION)
    }

    fn ask_and_hide_answer_bytes(
        &self,
        question: &bstr::BStr,
    ) -> anyhow::Result<Option<bstr::BString>> {
        let sanitized_question = Self::sanitize(question, true);
        let mut question = Question::new(sanitized_question, InputValue::Null);
        // setHidden only throws when an autocompleter is set, which is not the case here.
        question
            .set_hidden(true)
            .expect("a freshly constructed question has no autocompleter");

        match self.ask_question(&question, Osc7501ProgramStatusEncoder::KIND_AUTH)? {
            InputValue::String(answer) => Ok(Some(answer)),
            InputValue::Null => Ok(None),
            other => panic!("a hidden question answered {:?}, not a string", other),
        }
    }

    fn select_bytes(
        &self,
        question: &bstr::BStr,
        choices: IndexMap<BString, BString>,
        default: InputValue,
        attempts: Option<i64>,
        error_message: &bstr::BStr,
        multiselect: bool,
    ) -> anyhow::Result<InputValue> {
        let sanitized_choices: IndexMap<BString, BString> = choices
            .iter()
            .map(|(key, choice)| (key.clone(), Self::sanitize(choice, true)))
            .collect();
        // Empty choices raise a LogicException (programmer error in PHP).
        let mut question = ChoiceQuestion::new(
            Self::sanitize(question, true),
            sanitized_choices,
            Self::sanitize_default(default),
        )
        .expect("select() always provides at least one choice");
        // PHP: IOInterface requires false, and Question requires null or int
        question
            .set_max_attempts(attempts.filter(|&attempts| attempts != 0))
            .expect("select() max attempts must be a positive value");
        question.set_error_message(error_message);
        question.set_multiselect(multiselect);

        let result = self.ask_question(&question, Osc7501ProgramStatusEncoder::KIND_QUESTION)?;

        // PHP: $isAssoc = (bool) \count(array_filter(array_keys($choices), 'is_string'));
        let is_assoc = choices.keys().any(|k| canonical_int_key(k).is_none());
        if is_assoc {
            return Ok(result);
        }

        let InputValue::Array(result) = result else {
            // (string) array_search($result, $choices, true)
            return Ok(InputValue::String(
                choices
                    .iter()
                    .find(|(_, choice)| InputValue::String((*choice).clone()) == result)
                    .map(|(index, _)| index.clone())
                    .unwrap_or_default(),
            ));
        };

        let mut results: Vec<BString> = vec![];
        for (index, choice) in &choices {
            if result.contains(choice) {
                results.push(index.clone());
            }
        }

        Ok(InputValue::Array(results))
    }

    fn get_authentications(
        &self,
    ) -> IndexMap<bstr::BString, IndexMap<bstr::BString, Option<bstr::BString>>> {
        <Self as BaseIO>::get_authentications(self)
    }

    fn has_authentication(&self, repository_name: &bstr::BStr) -> bool {
        <Self as BaseIO>::has_authentication(self, repository_name)
    }

    fn get_authentication(
        &self,
        repository_name: &bstr::BStr,
    ) -> IndexMap<bstr::BString, Option<bstr::BString>> {
        <Self as BaseIO>::get_authentication(self, repository_name)
    }

    fn error_bytes(&self, message: &bstr::BStr, context: &[(&bstr::BStr, &bstr::BStr)]) {
        <Self as BaseIO>::error(self, message, context);
    }

    fn warning_bytes(&self, message: &bstr::BStr, context: &[(&bstr::BStr, &bstr::BStr)]) {
        <Self as BaseIO>::warning(self, message, context);
    }

    fn debug_bytes(&self, message: &bstr::BStr, context: &[(&bstr::BStr, &bstr::BStr)]) {
        <Self as BaseIO>::debug(self, message, context);
    }

    fn set_authentication(
        &self,
        repository_name: bstr::BString,
        username: bstr::BString,
        password: Option<bstr::BString>,
    ) {
        <Self as BaseIO>::set_authentication(self, repository_name, username, password)
    }

    fn load_configuration(&self, config: &Config) -> anyhow::Result<()> {
        <Self as BaseIO>::load_configuration(self, config)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn php_class(&self) -> Option<&'static BStr> {
        Some(BStr::new("Composer\\IO\\ConsoleIO"))
    }

    fn as_base_io(&self) -> Option<&dyn BaseIO> {
        Some(self)
    }

    fn enable_debugging(&self, start_time: f64) {
        self.enable_debugging(start_time)
    }
}

impl BaseIO for ConsoleIO {
    fn authentications(
        &self,
    ) -> &PhpProp<
        std::rc::Rc<
            indexmap::IndexMap<
                bstr::BString,
                indexmap::IndexMap<bstr::BString, Option<bstr::BString>>,
            >,
        >,
    > {
        &self.authentications
    }
}
