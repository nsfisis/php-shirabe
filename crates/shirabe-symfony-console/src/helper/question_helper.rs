//! ref: composer/vendor/symfony/console/Helper/QuestionHelper.php sha1:8abb8babab68ebd26d086355a98f61bb83b8f5b7

use crate::exception::{InvalidArgumentException, MissingInputException, RuntimeException};
use crate::formatter::{OutputFormatter, OutputFormatterStyle};
use crate::helper::{FormatBlockMessages, Helper, HelperInterface, HelperSet};
use crate::input::{InputInterface, InputValue};
use crate::output::{
    ConsoleOutput, ConsoleOutputInterface, ConsoleSectionOutput, OutputInterface, output_interface,
};
use crate::question::{ChoiceQuestion, QuestionInterface};
use crate::{Cursor, Terminal};
use bstr::{B, BStr, BString, ByteSlice as _};
use shirabe_php_shim::{
    Exception, PHP_EOL, PhpResource, SEEK_SET, ToPhpString, bformat, explode, feof, fgetc, fgets,
    fopen, fread, fseek, ftell, function_exists, mb_detect_encoding, mb_strlen, ord,
    path_from_bytes, php_fopen_resource, rewind, rtrim, sapi_windows_cp_conv, sapi_windows_cp_get,
    sapi_windows_cp_set, shell_exec, stdin, str_bitand, str_repeat, stream_copy_to_stream,
    stream_get_meta_data, stream_isatty, stream_select, stream_set_blocking, strlen, substr, trim,
};
use shirabe_symfony_string::s;

/// The QuestionHelper class provides helpers to interact with the user.
#[derive(Debug, Default)]
pub struct QuestionHelper {
    inner: Helper,
    input_stream: Option<PhpResource>,
    /// Test-only seam. Always `None` in production; see [`QuestionHelper::__mock_ask`].
    ask_mock: Option<AskMock>,
}

/// For testing only. What a mocked `ask()` runs.
struct AskMock(Box<dyn FnMut() -> anyhow::Result<InputValue>>);

impl std::fmt::Debug for AskMock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AskMock")
    }
}

/// self::$stty
static STTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// self::$stdinIsInteractive
static STDIN_IS_INTERACTIVE: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

/// PHP dispatches `$this->writePrompt()` / `$this->writeError()` virtually, and
/// `SymfonyQuestionHelper` overrides both protected methods. The embedded-super port expresses
/// that late binding as a trait: the template methods are provided here and reach the overridable
/// hooks through `Self`, while `inner()` reaches the base-class state. PHP has no such interface;
/// the invented name follows the `QuestionInterface` precedent.
pub trait QuestionHelperInterface {
    fn inner(&self) -> &QuestionHelper;

    fn inner_mut(&mut self) -> &mut QuestionHelper;

    /// Asks a question to the user.
    fn ask(
        &mut self,
        input: &mut dyn InputInterface,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
        question: &impl QuestionInterface,
    ) -> anyhow::Result<Result<InputValue, MissingInputException>> {
        if let Some(AskMock(ask)) = &mut self.inner_mut().ask_mock {
            return ask().map(Ok);
        }

        let mut output = output;
        let error_output = {
            let borrowed = output.borrow();
            (*borrowed)
                .as_any()
                .downcast_ref::<ConsoleOutput>()
                .map(|console_output| console_output.get_error_output())
        };
        if let Some(error_output) = error_output {
            output = error_output;
        }

        if !input.is_interactive() {
            return Ok(Ok(self.inner().get_default_answer(question)?));
        }

        if let Some(streamable) = input.as_streamable()
            && let Some(stream) = streamable.get_stream()
        {
            self.inner_mut().input_stream = Some(stream);
        }

        let result: anyhow::Result<Result<InputValue, MissingInputException>> = (|| {
            if question.get_validator().is_none() {
                return self.do_ask(std::rc::Rc::clone(&output), question);
            }

            let interviewer = || self.do_ask(std::rc::Rc::clone(&output), question);

            self.validate_attempts(&interviewer, std::rc::Rc::clone(&output), question)
        })();

        let result = result?;
        match result {
            Ok(value) => Ok(Ok(value)),
            Err(exception) => {
                input.set_interactive(false);

                let fallback_output = self.inner().get_default_answer(question)?;
                if fallback_output.is_null() {
                    return Ok(Err(exception));
                }

                Ok(Ok(fallback_output))
            }
        }
    }

    /// Asks the question to the user (PHP private; on the trait so it can late-bind the hooks).
    fn do_ask(
        &self,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
        question: &impl QuestionInterface,
    ) -> anyhow::Result<Result<InputValue, MissingInputException>> {
        self.write_prompt(std::rc::Rc::clone(&output), question);

        let input_stream = self.inner().input_stream.clone().unwrap_or_else(stdin);
        let autocomplete = question.get_autocompleter_callback();

        let ret: BString;

        if let Some(autocomplete) = autocomplete
            && STTY.load(std::sync::atomic::Ordering::SeqCst)
            && Terminal::has_stty_available()
        {
            let callback = autocomplete;
            // The autocompleter callback yields an iterable (Option here); PHP
            // treats a null result as an empty list of suggestions.
            let callback = move |input: &BStr| callback(input).unwrap_or_default();
            let autocomplete = match self.inner().autocomplete(
                std::rc::Rc::clone(&output),
                question,
                &input_stream,
                &callback,
            ) {
                Ok(value) => value,
                Err(exception) => return Ok(Err(exception)),
            };
            ret = if question.is_trimmable() {
                trim(&autocomplete)
            } else {
                autocomplete
            };
        } else {
            // `false` until a response is read.
            let mut r: Option<BString> = None;
            if question.is_hidden() {
                match self.inner().get_hidden_response(
                    std::rc::Rc::clone(&output),
                    &input_stream,
                    question.is_trimmable(),
                )? {
                    Ok(hidden_response) => {
                        r = Some(if question.is_trimmable() {
                            trim(&hidden_response)
                        } else {
                            hidden_response
                        });
                    }
                    Err(e) => {
                        if !question.is_hidden_fallback() {
                            return Err(e.into());
                        }
                    }
                }
            }

            ret = match r {
                Some(r) => r,
                None => {
                    let is_blocked = stream_get_meta_data(&input_stream).blocked;

                    if !is_blocked {
                        stream_set_blocking(&input_stream, true);
                    }

                    let read = self.inner().read_input(&input_stream, question);

                    if !is_blocked {
                        stream_set_blocking(&input_stream, false);
                    }

                    let Some(read) = read else {
                        return Ok(Err(MissingInputException::new("Aborted.")));
                    };
                    if question.is_trimmable() {
                        trim(&read)
                    } else {
                        read
                    }
                }
            };
        }

        {
            let borrowed = output.borrow();
            if let Some(section_output) =
                (*borrowed).as_any().downcast_ref::<ConsoleSectionOutput>()
            {
                section_output.add_content(ret.as_bstr());
            }
        }

        let ret = if strlen(&ret) > 0 {
            InputValue::String(ret)
        } else {
            question.get_default()
        };

        if let Some(normalizer) = question.get_normalizer() {
            return Ok(Ok(normalizer(ret)));
        }

        Ok(Ok(ret))
    }

    /// Validates an attempt (PHP private; on the trait so it can late-bind the hooks).
    fn validate_attempts(
        &self,
        interviewer: &dyn Fn() -> anyhow::Result<Result<InputValue, MissingInputException>>,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
        question: &impl QuestionInterface,
    ) -> anyhow::Result<Result<InputValue, MissingInputException>> {
        let mut error: Option<Exception> = None;
        let mut attempts = question.get_max_attempts();

        loop {
            // while (null === $attempts || $attempts--)
            match attempts {
                None => {}
                Some(0) => break,
                Some(n) => attempts = Some(n - 1),
            }

            if let Some(ref error) = error {
                self.write_error(std::rc::Rc::clone(&output), error);
            }

            let interviewed = match interviewer()? {
                Ok(value) => value,
                Err(missing) => return Ok(Err(missing)),
            };

            match question.get_validator().unwrap()(interviewed) {
                Ok(value) => return Ok(Ok(value)),
                Err(e) => {
                    // PHP: `catch (RuntimeException $e) { throw $e; } catch (\Exception $error) {}`.
                    // The validator return type is fixed to InvalidArgumentException here, so the
                    // RuntimeException rethrow branch is statically unreachable; record the error
                    // and retry.
                    error = Some(Exception::with_code(
                        e.get_message().to_owned(),
                        e.get_code(),
                    ));
                }
            }
        }

        // throw $error;
        Err(error.expect("a question has at least one attempt").into())
    }

    /// Outputs the question prompt (PHP protected; the overridable hook).
    fn write_prompt(
        &self,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
        question: &impl QuestionInterface,
    ) {
        self.inner().write_prompt(output, question);
    }

    /// Outputs an error message (PHP protected; the overridable hook).
    fn write_error(
        &self,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
        error: &Exception,
    ) {
        self.inner().write_error(output, error);
    }
}

impl QuestionHelperInterface for QuestionHelper {
    fn inner(&self) -> &QuestionHelper {
        self
    }

    fn inner_mut(&mut self) -> &mut QuestionHelper {
        self
    }
}

impl QuestionHelper {
    /// For testing only. A helper whose `ask()` is replaced by `ask`, like a PHPUnit mock of it.
    pub fn __mock_ask(ask: Box<dyn FnMut() -> anyhow::Result<InputValue>>) -> Self {
        Self {
            ask_mock: Some(AskMock(ask)),
            ..Self::default()
        }
    }

    pub fn get_name(&self) -> BString {
        "question".into()
    }

    /// Prevents usage of stty.
    pub fn disable_stty() {
        STTY.store(false, std::sync::atomic::Ordering::SeqCst);
    }

    fn get_default_answer(
        &self,
        question: &impl QuestionInterface,
    ) -> Result<InputValue, InvalidArgumentException> {
        let default = question.get_default();

        if default.is_null() {
            return Ok(default);
        }

        if let Some(validator) = question.get_validator() {
            // call_user_func($question->getValidator(), $default)
            return validator(default);
        } else if let Some(choice_question) = question.as_choice() {
            let choices = choice_question.get_choices();

            if !choice_question.is_multiselect() {
                return Ok(choices
                    .get(B(&default.array_key()))
                    .cloned()
                    .map(InputValue::String)
                    .unwrap_or(default));
            }

            let resolved: Vec<BString> = explode(",", default.to_php_string())
                .into_iter()
                .map(|v| {
                    let v = if question.is_trimmable() { trim(&v) } else { v };
                    choices.get(B(&v)).cloned().unwrap_or(v)
                })
                .collect();

            return Ok(InputValue::Array(resolved));
        }

        Ok(default)
    }

    /// Outputs the question prompt.
    fn write_prompt(
        &self,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
        question: &impl QuestionInterface,
    ) {
        let mut message = BString::from(question.get_question());

        if let Some(choice_question) = question.as_choice() {
            let mut lines = vec![BString::from(question.get_question())];
            lines.extend(self.format_choice_question_choices(choice_question, "info".into()));
            output
                .borrow()
                .writeln(&lines, output_interface::OUTPUT_NORMAL);

            message = BString::from(choice_question.get_prompt());
        }

        output
            .borrow()
            .write(&[message], false, output_interface::OUTPUT_NORMAL);
    }

    pub(crate) fn format_choice_question_choices(
        &self,
        question: &ChoiceQuestion,
        tag: &BStr,
    ) -> Vec<BString> {
        let mut messages: Vec<BString> = vec![];

        let choices = question.get_choices();
        let max_width = choices.keys().map(Helper::width).max().unwrap_or(0);

        for (key, value) in choices {
            let padding = str_repeat(" ", (max_width - Helper::width(key)) as usize);

            messages.push(bformat!("  [<{tag}>{key}{padding}</{tag}>] {value}"));
        }

        messages
    }

    /// Outputs an error message.
    fn write_error(
        &self,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
        error: &Exception,
    ) {
        let message = if let Some(helper_set) = self
            .get_helper_set()
            .filter(|helper_set| helper_set.borrow().has(BStr::new("formatter")))
        {
            let formatter = helper_set.borrow().get_formatter();

            formatter.borrow().format_block(
                FormatBlockMessages::String(error.get_message().into()),
                "error".into(),
                false,
            )
        } else {
            bformat!("<error>{}</error>", error.get_message())
        };

        output
            .borrow()
            .writeln(&[message], output_interface::OUTPUT_NORMAL);
    }

    /// Autocompletes a question.
    fn autocomplete(
        &self,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
        question: &impl QuestionInterface,
        input_stream: &PhpResource,
        autocomplete: &dyn Fn(&BStr) -> Vec<BString>,
    ) -> Result<BString, MissingInputException> {
        let cursor = Cursor::new(std::rc::Rc::clone(&output), Some(input_stream.clone()));

        let mut full_choice = BString::default();
        let mut ret = BString::default();

        let mut i: i64 = 0;
        let mut ofs: i64 = -1;
        let mut matches = autocomplete(ret.as_ref());
        let mut num_matches = matches.len() as i64;

        let stty_mode = shell_exec("stty -g").unwrap_or_default();
        let is_stdin = stream_get_meta_data(input_stream)
            .uri
            .is_some_and(|uri| uri == "php://stdin");
        let mut r = vec![input_stream.clone()];
        let w: Vec<PhpResource> = vec![];

        // Disable icanon (so we can fread each keypress) and echo (we'll do echoing here instead)
        shell_exec("stty -icanon -echo");

        // Add highlighted text style
        output.borrow().get_formatter().borrow_mut().set_style(
            bstr::BStr::new("hl"),
            Box::new(OutputFormatterStyle::new(
                Some(bstr::BStr::new("black")),
                Some(bstr::BStr::new("white")),
                vec![],
            )),
        );

        // Read a keypress
        while !feof(input_stream) {
            while is_stdin
                && Some(0) == stream_select(&mut r, &mut w.clone(), &mut w.clone(), 0, Some(100))
            {
                // Give signal handlers a chance to run
                r = vec![input_stream.clone()];
            }
            let mut c = fread(input_stream, 1);

            // as opposed to fgets(), fread() returns an empty string when the stream content is empty, not false.
            if c.is_none()
                || (ret.is_empty()
                    && c.as_deref() == Some(b"".as_slice())
                    && question.get_default().is_null())
            {
                shell_exec(bformat!("stty {stty_mode}"));
                return Err(MissingInputException::new("Aborted."));
            } else if c.as_deref() == Some(b"\x7f".as_slice()) {
                // Backspace Character
                if 0 == num_matches && 0 != i {
                    i -= 1;
                    cursor.move_left(s(&full_choice).slice(-1, None).width(false));

                    full_choice = Helper::substr(&full_choice, 0, Some(i));
                }

                if 0 == i {
                    ofs = -1;
                    matches = autocomplete(ret.as_ref());
                    num_matches = matches.len() as i64;
                } else {
                    num_matches = 0;
                }

                // Pop the last character off the end of our string
                ret = Helper::substr(&ret, 0, Some(i));
            } else if c.as_deref() == Some(b"\x1b".as_slice()) {
                // Did we read an escape sequence?
                let escape = fread(input_stream, 2).unwrap_or_default();
                let cc = [c.clone().unwrap_or_default(), escape].concat();
                c = Some(cc.clone());

                // A = Up Arrow. B = Down Arrow
                let c2 = cc.get(2).copied();
                if c2 == Some(b'A') || c2 == Some(b'B') {
                    if c2 == Some(b'A') && -1 == ofs {
                        ofs = 0;
                    }

                    if 0 == num_matches {
                        continue;
                    }

                    ofs += if c2 == Some(b'A') { -1 } else { 1 };
                    ofs = (num_matches + ofs) % num_matches;
                }
            } else if ord(c.as_deref().unwrap_or_default()) < 32 {
                if c.as_deref() == Some(b"\t".as_slice()) || c.as_deref() == Some(b"\n".as_slice())
                {
                    if num_matches > 0 && -1 != ofs {
                        ret = matches[ofs as usize].clone();
                        // Echo out remaining chars for current match
                        let remaining_characters = substr(
                            &ret,
                            strlen(trim(self.most_recently_entered_value(&full_choice))),
                            None,
                        );
                        output.borrow().write(
                            std::slice::from_ref(&remaining_characters),
                            false,
                            output_interface::OUTPUT_NORMAL,
                        );
                        full_choice.extend_from_slice(&remaining_characters);
                        i = match mb_detect_encoding(&full_choice, None, true) {
                            None => strlen(&full_choice),
                            Some(encoding) => mb_strlen(&full_choice, &encoding),
                        };

                        let ret_for_filter = ret.clone();
                        matches = autocomplete(ret.as_ref())
                            .into_iter()
                            .filter(|m| {
                                ret_for_filter.is_empty()
                                    || m.starts_with(ret_for_filter.as_slice())
                            })
                            .collect();
                        ofs = -1;
                    }

                    if c.as_deref() == Some(b"\n".as_slice()) {
                        output.borrow().write(
                            &[bstr::BString::from("\n")],
                            false,
                            output_interface::OUTPUT_NORMAL,
                        );
                        break;
                    }

                    num_matches = 0;
                }

                continue;
            } else {
                let cur = c.clone().unwrap_or_default();
                if b"\x80".as_slice() <= cur.as_slice() {
                    let len = match str_bitand(&cur, b"\xf0").as_slice() {
                        b"\xc0" => 1,
                        b"\xd0" => 1,
                        b"\xe0" => 2,
                        b"\xf0" => 3,
                        _ => 0,
                    };
                    let extra = fread(input_stream, len).unwrap_or_default();
                    c = Some([cur, extra].concat());
                }

                let cur = BString::from(c.clone().unwrap_or_default());
                output.borrow().write(
                    std::slice::from_ref(&cur),
                    false,
                    output_interface::OUTPUT_NORMAL,
                );
                ret.extend_from_slice(&cur);
                full_choice.extend_from_slice(&cur);
                i += 1;

                let mut temp_ret = ret.clone();

                if let Some(choice_question) = question.as_choice()
                    && choice_question.is_multiselect()
                {
                    temp_ret = self.most_recently_entered_value(&full_choice);
                }

                num_matches = 0;
                ofs = 0;

                for value in autocomplete(ret.as_ref()) {
                    // If typed characters match the beginning chunk of value (e.g. [AcmeDe]moBundle)
                    if value.starts_with(temp_ret.as_slice()) {
                        if (num_matches as usize) < matches.len() {
                            matches[num_matches as usize] = value;
                        } else {
                            matches.push(value);
                        }
                        num_matches += 1;
                    }
                }
            }

            cursor.clear_line_after();

            if num_matches > 0 && -1 != ofs {
                cursor.save_position();
                // Write highlighted text, complete the partially entered response
                let characters_entered =
                    strlen(trim(self.most_recently_entered_value(&full_choice)));
                output.borrow().write(
                    &[bformat!(
                        "<hl>{}</hl>",
                        OutputFormatter::escape_trailing_backslash(substr(
                            &matches[ofs as usize],
                            characters_entered,
                            None,
                        ))
                    )],
                    false,
                    output_interface::OUTPUT_NORMAL,
                );
                cursor.restore_position();
            }
        }

        // Reset stty so it behaves normally again
        shell_exec(bformat!("stty {stty_mode}"));

        Ok(full_choice)
    }

    fn most_recently_entered_value(&self, entered: &[u8]) -> BString {
        // Determine the most recent value that the user entered
        if !entered.contains(&b',') {
            return entered.into();
        }

        let choices = explode(",", entered);
        let last_choice = trim(&choices[choices.len() - 1]);
        if !last_choice.is_empty() {
            return last_choice;
        }

        entered.into()
    }

    /// Gets a hidden response from user.
    fn get_hidden_response(
        &self,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
        input_stream: &PhpResource,
        trimmable: bool,
    ) -> anyhow::Result<Result<BString, RuntimeException>> {
        if cfg!(windows) {
            // PHP runs Symfony's bundled `Resources/bin/hiddeninput.exe` through `shell_exec`.
            // `hidden_input()` does the same work in-process.
            let s_exec = hidden_input();
            let value = if trimmable { rtrim(&s_exec) } else { s_exec };
            output
                .borrow()
                .writeln(&[bstr::BString::default()], output_interface::OUTPUT_NORMAL);

            return Ok(Ok(value));
        }

        let mut stty_mode = BString::default();
        if STTY.load(std::sync::atomic::Ordering::SeqCst) && Terminal::has_stty_available() {
            stty_mode = shell_exec("stty -g").unwrap_or_default();
            shell_exec("stty -echo");
        } else if self.is_interactive_input(input_stream) {
            return Ok(Err(RuntimeException::new("Unable to hide the response.")));
        }

        let value = fgets(input_stream, Some(4096));

        if STTY.load(std::sync::atomic::Ordering::SeqCst) && Terminal::has_stty_available() {
            shell_exec(bformat!("stty {stty_mode}"));
        }

        let mut value = match value {
            Some(value) => value,
            None => {
                return Err(MissingInputException::new("Aborted.").into());
            }
        };
        if trimmable {
            value = trim(&value);
        }
        output
            .borrow()
            .writeln(&[bstr::BString::default()], output_interface::OUTPUT_NORMAL);

        Ok(Ok(value))
    }

    fn is_interactive_input(&self, input_stream: &PhpResource) -> bool {
        let uri = stream_get_meta_data(input_stream).uri;
        if uri.is_none_or(|uri| uri != "php://stdin") {
            return false;
        }

        let mut stdin_is_interactive = STDIN_IS_INTERACTIVE.lock().unwrap();
        if let Some(value) = *stdin_is_interactive {
            return value;
        }

        let value = stream_isatty(&php_fopen_resource("php://stdin", "r"));
        *stdin_is_interactive = Some(value);
        value
    }

    /// Reads one or more lines of input and returns what is read, or `None` for PHP's `false`.
    fn read_input(
        &self,
        input_stream: &PhpResource,
        question: &impl QuestionInterface,
    ) -> Option<BString> {
        if !question.is_multiline() {
            let cp = self.set_io_codepage();
            let ret = fgets(input_stream, Some(4096));

            return self.reset_io_codepage(cp, ret);
        }

        let multi_line_stream_reader = self.clone_input_stream(input_stream)?;

        let mut ret = BString::default();
        let cp = self.set_io_codepage();
        loop {
            let char = fgetc(&multi_line_stream_reader);
            let char = match char {
                Some(char) => char,
                None => break,
            };
            if PHP_EOL.as_bytes() == [ret.as_slice(), char.as_slice()].concat() {
                break;
            }
            ret.extend_from_slice(&char);
        }

        self.reset_io_codepage(cp, Some(ret))
    }

    /// Sets console I/O to the host code page.
    fn set_io_codepage(&self) -> i64 {
        if function_exists("sapi_windows_cp_set") {
            let cp = sapi_windows_cp_get(None);
            sapi_windows_cp_set(sapi_windows_cp_get(Some(BStr::new("oem"))));

            return cp;
        }

        0
    }

    /// Sets console I/O to the specified code page and converts the user input.
    ///
    /// `None` stands for PHP's `false`.
    fn reset_io_codepage(&self, cp: i64, input: Option<BString>) -> Option<BString> {
        let mut input = input;
        if 0 != cp {
            sapi_windows_cp_set(cp);

            if let Some(value) = &input
                && !value.is_empty()
            {
                input = Some(sapi_windows_cp_conv(
                    sapi_windows_cp_get(Some(BStr::new("oem"))),
                    cp,
                    value,
                ));
            }
        }

        input
    }

    /// Clones an input stream in order to act on one instance of the same
    /// stream without affecting the other instance.
    fn clone_input_stream(&self, input_stream: &PhpResource) -> Option<PhpResource> {
        let stream_meta_data = stream_get_meta_data(input_stream);
        let seekable = stream_meta_data.seekable;
        let mode = stream_meta_data.mode;
        let uri = stream_meta_data.uri;

        let uri = uri?;

        let clone_stream = fopen(path_from_bytes(&uri), &mode).ok()?;

        // For seekable and writable streams, add all the same data to the
        // cloned stream and then seek to the same offset.
        if seekable && !matches!(mode.as_slice(), b"r" | b"rb" | b"rt") {
            let offset = ftell(input_stream).unwrap_or(0);
            rewind(input_stream);
            stream_copy_to_stream(input_stream, &clone_stream);
            fseek(input_stream, offset, SEEK_SET);
            fseek(&clone_stream, offset, SEEK_SET);
        }

        Some(clone_stream)
    }
}

impl HelperInterface for QuestionHelper {
    fn set_helper_set(&mut self, helper_set: Option<std::rc::Rc<std::cell::RefCell<HelperSet>>>) {
        self.inner.set_helper_set(helper_set);
    }

    fn get_helper_set(&self) -> Option<std::rc::Rc<std::cell::RefCell<HelperSet>>> {
        self.inner.get_helper_set()
    }

    fn get_name(&self) -> BString {
        self.get_name()
    }
}

/// The output of `hiddeninput.exe` (https://github.com/Seldaek/hidden-input): it turns off the
/// echo of the console input, reads one line from stdin and prints it followed by a CRLF. Like the
/// executable, it ignores console API failures (stdin not being a console) and leaves the echo
/// turned off.
#[cfg(windows)]
fn hidden_input() -> BString {
    // SAFETY: the functions take no pointer other than `mode`, which outlives the calls, and
    // accept any handle value, including an invalid one.
    let h_stdin = unsafe {
        let h_stdin = windows_sys::Win32::System::Console::GetStdHandle(
            windows_sys::Win32::System::Console::STD_INPUT_HANDLE,
        );
        let mut mode: windows_sys::Win32::System::Console::CONSOLE_MODE = 0;
        windows_sys::Win32::System::Console::GetConsoleMode(h_stdin, &mut mode);
        windows_sys::Win32::System::Console::SetConsoleMode(
            h_stdin,
            mode & !windows_sys::Win32::System::Console::ENABLE_ECHO_INPUT,
        );
        h_stdin
    };

    // The executable reads stdin with `ReadFile` through the CRT in text mode, so the bytes are
    // in the console input code page. The text mode turns CRLF into LF and, unless stdin is a
    // character device, ends the input at Ctrl+Z. It reads one byte at a time because, unlike the
    // executable, this process keeps reading stdin afterwards.
    // SAFETY: `GetFileType` accepts any handle value.
    let is_device = unsafe { windows_sys::Win32::Storage::FileSystem::GetFileType(h_stdin) }
        == windows_sys::Win32::Storage::FileSystem::FILE_TYPE_CHAR;
    let read_byte = || {
        let mut byte = 0u8;
        let mut read = 0u32;
        // SAFETY: `byte` and `read` outlive the call, the buffer size matches `byte`, and the
        // handle is not opened for overlapped I/O, so no `OVERLAPPED` is needed.
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::ReadFile(
                h_stdin,
                &mut byte,
                1,
                &mut read,
                std::ptr::null_mut(),
            )
        };
        (ok != 0 && read == 1 && (is_device || byte != 0x1a)).then_some(byte)
    };

    let mut line = Vec::new();
    let mut pending = read_byte();
    while let Some(byte) = pending {
        pending = read_byte();
        match byte {
            b'\n' => break,
            b'\r' if pending == Some(b'\n') => break,
            _ => line.push(byte),
        }
    }
    line.extend_from_slice(b"\r\n");
    BString::from(line)
}

#[cfg(not(windows))]
fn hidden_input() -> BString {
    unreachable!("hiddeninput.exe is only run on Windows")
}
