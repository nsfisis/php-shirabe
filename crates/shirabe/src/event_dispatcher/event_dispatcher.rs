//! ref: composer/src/Composer/EventDispatcher/EventDispatcher.php sha1:b0becb54d769145a7aae243fec14fc1e9e735f83

use crate::autoload::ClassLoader;
use crate::composer::{PartialComposerHandle, PartialComposerWeakHandle};
use crate::dependency_resolver::AnyTransaction;
use crate::dependency_resolver::operation::AnyOperation;
use crate::event_dispatcher::{
    Event, EventFlags, EventInterface, EventSubscriberInterface, ScriptExecutionException,
    SubscribedEventEntry,
};
use crate::installer::{BinaryInstaller, InstallerEvent, PackageEvent};
use crate::io::{IOInterface, IOInterfaceWrite, QUIET, VERBOSE};
use crate::php_worker::callable;
use crate::php_worker::runtime::PhpRuntime;
use crate::repository::InstalledRepositoryInterfaceHandle;
use crate::script::Event as ScriptEvent;
use crate::util::{Platform, ProcessExecutor};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    Catch as _, InvalidArgumentException, PhpMixed, PhpProp, RuntimeException, ToPhpString,
    array_pop, array_push, bformat, boolval, explode, explode_with_limit, file_exists, hash,
    implode, ini_get, is_dir, krsort, os_str_from_bytes, path_from_bytes, path_to_bytes, php_regex,
    preg_is_match, preg_match, preg_match_all, preg_quote, preg_replace, preg_replace_callback,
    realpath, str_replace, strlen, strpos, strtoupper, substr, trim_chars,
};
use shirabe_symfony_console::output::output_interface;
use shirabe_symfony_process::{ExecutableFinder, PhpExecutableFinder};

/// Represents a callable listener. PHP's `callable` may be a string (command, script, or
/// "Class::method"), a `[object|string, method]` pair, or a `\Closure`.
#[derive(Clone)]
pub enum Callable {
    String(BString),
    /// `[$className, $methodName]` array callable naming a static method of a class in the PHP
    /// child process. An array callable whose first element is an object is a
    /// [`Callable::ObjectMethod`].
    ArrayCallable(BString, BString),
    /// PHP `\Closure`, invoked with the event exactly like `$callable($event)` in
    /// `EventDispatcher::doDispatch`. Today this is only produced by Composer's own commands
    /// registering an inline listener on themselves (e.g. `RequireCommand`'s
    /// `dependencyResolutionCompleted` tracker) — Plugin-supplied closures remain out of scope
    /// pending Plugin API.
    Closure(std::rc::Rc<dyn Fn(&dyn EventInterface) -> PhpMixed>),
    /// `[$object, $methodName]` array callable, such as the ones `addSubscriber` registers.
    ObjectMethod(std::rc::Rc<dyn CallableObject>, BString),
}

/// The object half of an `[$object, $methodName]` callable. PHP's array callable captures the
/// object itself, so an implementor stands for one object, whichever side of the PHP worker
/// boundary owns it.
pub trait CallableObject: std::any::Any + std::fmt::Debug {
    /// PHP: `get_class($object)`.
    fn get_class_name(&self) -> BString;

    /// PHP: `is_callable([$object, $methodName])`.
    fn is_callable_method(&self, method_name: &BStr) -> anyhow::Result<bool>;

    /// PHP: `$object->$methodName($event)`. Answers whether the method returned `false`.
    fn call_method_with_event(
        &self,
        method_name: &BStr,
        event: &std::rc::Rc<dyn EventInterface>,
    ) -> anyhow::Result<bool>;

    /// PHP: `$object === $other`.
    fn is_same_object(&self, other: &dyn CallableObject) -> bool;
}

impl std::fmt::Debug for Callable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Callable::String(s) => f.debug_tuple("String").field(s).finish(),
            Callable::ArrayCallable(first, method) => f
                .debug_tuple("ArrayCallable")
                .field(first)
                .field(method)
                .finish(),
            Callable::Closure(_) => f.write_str("Closure(..)"),
            Callable::ObjectMethod(object, method) => f
                .debug_tuple("ObjectMethod")
                .field(object)
                .field(method)
                .finish(),
        }
    }
}

/// The Event Dispatcher.
///
/// Example in command:
///     `$dispatcher = new EventDispatcher($this->requireComposer(), $this->getApplication()->getIO());`
///     // ...
///     `$dispatcher->dispatch(ScriptEvents::POST_INSTALL_CMD);`
#[derive(Debug)]
pub struct EventDispatcher {
    composer: PartialComposerWeakHandle,
    io: std::rc::Rc<dyn IOInterface>,
    loader: PhpProp<Option<std::rc::Rc<ClassLoader>>>,
    process: std::rc::Rc<ProcessExecutor>,
    listeners: PhpProp<std::rc::Rc<IndexMap<BString, IndexMap<i64, Vec<Callable>>>>>,
    run_scripts: PhpProp<bool>,
    event_stack: PhpProp<std::rc::Rc<Vec<BString>>>,
    skip_scripts: Vec<BString>,
    previous_hash: PhpProp<Option<BString>>,
    previous_listeners: PhpProp<std::rc::Rc<IndexMap<BString, bool>>>,
    /// For testing only. Mirrors PHPUnit's `getMockBuilder(EventDispatcher)->onlyMethods(['getListeners'])`:
    /// when set, `get_listeners` returns this closure's result verbatim instead of resolving
    /// registered listeners and package scripts.
    get_listeners_override: PhpProp<Option<std::rc::Rc<GetListenersOverride>>>,
    /// For testing only. Mirrors PHPUnit's `getMockBuilder(EventDispatcher)->onlyMethods(['dispatchScript'])`:
    /// when set, `dispatch_script` returns this closure's result instead of building and
    /// dispatching a script event.
    dispatch_script_override: PhpProp<Option<std::rc::Rc<DispatchScriptOverride>>>,
}

/// For testing only. Holds a closure standing in for an overridden `getListeners` method.
pub struct GetListenersOverride(pub Box<dyn Fn(&dyn EventInterface) -> Vec<Callable>>);

impl std::fmt::Debug for GetListenersOverride {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GetListenersOverride(..)")
    }
}

/// For testing only. Holds a closure standing in for an overridden `dispatchScript` method.
pub struct DispatchScriptOverride(
    pub Box<dyn Fn(&BStr, bool, &[BString], &EventFlags) -> anyhow::Result<i64>>,
);

impl std::fmt::Debug for DispatchScriptOverride {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DispatchScriptOverride(..)")
    }
}

impl EventDispatcher {
    pub fn new(
        composer: PartialComposerWeakHandle,
        io: std::rc::Rc<dyn IOInterface>,
        process: Option<std::rc::Rc<ProcessExecutor>>,
    ) -> Self {
        let process =
            process.unwrap_or_else(|| std::rc::Rc::new(ProcessExecutor::new(Some(io.clone()))));
        let event_stack: Vec<BString> = Vec::new();
        let skip_scripts_env = Platform::get_env("COMPOSER_SKIP_SCRIPTS").unwrap_or_default();
        let skip_scripts: Vec<BString> = explode(",", &skip_scripts_env)
            .iter()
            .map(|v| trim_chars(v, " \t\n\r\0\u{0B}"))
            .filter(|val| !val.is_empty())
            .collect();
        Self {
            composer,
            io,
            loader: PhpProp::new(None),
            process,
            listeners: PhpProp::default(),
            run_scripts: PhpProp::new(true),
            event_stack: PhpProp::new(std::rc::Rc::new(event_stack)),
            skip_scripts,
            previous_hash: PhpProp::new(None),
            previous_listeners: PhpProp::default(),
            get_listeners_override: PhpProp::new(None),
            dispatch_script_override: PhpProp::new(None),
        }
    }

    /// For testing only. Installs a closure that overrides `get_listeners`, mirroring
    /// PHPUnit's `onlyMethods(['getListeners'])->will($this->returnValue(...))` /
    /// `->will($this->returnCallback(...))`.
    pub fn __set_get_listeners_override(
        &self,
        callback: Box<dyn Fn(&dyn EventInterface) -> Vec<Callable>>,
    ) {
        self.get_listeners_override
            .set(Some(std::rc::Rc::new(GetListenersOverride(callback))));
    }

    /// For testing only. Installs a closure that overrides `dispatch_script`, mirroring PHPUnit's
    /// `onlyMethods(['dispatchScript'])->willReturnCallback(...)`.
    pub fn __set_dispatch_script_override(
        &self,
        callback: Box<dyn Fn(&BStr, bool, &[BString], &EventFlags) -> anyhow::Result<i64>>,
    ) {
        self.dispatch_script_override
            .set(Some(std::rc::Rc::new(DispatchScriptOverride(callback))));
    }

    /// For testing only. Exposes the protected `getPhpExecCommand`, mirroring the PHP tests'
    /// `new \ReflectionMethod($dispatcher, 'getPhpExecCommand')`.
    pub fn __get_php_exec_command(&self) -> anyhow::Result<BString> {
        self.get_php_exec_command()
    }

    /// Set whether script handlers are active or not
    pub fn set_run_scripts(&self, run_scripts: bool) {
        self.run_scripts.set(run_scripts);
    }

    /// Dispatch an event
    pub fn dispatch(
        &self,
        event_name: Option<&BStr>,
        event: Option<std::rc::Rc<dyn EventInterface>>,
    ) -> anyhow::Result<i64> {
        match event {
            None => {
                let name = event_name.ok_or_else(|| -> anyhow::Error {
                    InvalidArgumentException::new(BString::from("If no $event is passed in to Composer\\EventDispatcher\\EventDispatcher::dispatch you have to pass in an $eventName, got null.")).into()
                })?;
                let event: std::rc::Rc<dyn EventInterface> =
                    std::rc::Rc::new(Event::new(name, Vec::new(), EventFlags::default()));
                self.do_dispatch(&event)
            }
            Some(event) => self.do_dispatch(&event),
        }
    }

    /// Dispatch a script event.
    pub fn dispatch_script(
        &self,
        event_name: &BStr,
        dev_mode: bool,
        additional_args: Vec<BString>,
        flags: EventFlags,
    ) -> anyhow::Result<i64> {
        if let Some(over) = self.dispatch_script_override.cloned() {
            return (over.0)(event_name, dev_mode, &additional_args, &flags);
        }

        let composer = self.composer();
        assert!(
            composer.is_full(),
            "This should only be reached with a fully loaded Composer"
        );

        let event = ScriptEvent::new(
            event_name,
            composer.as_full().expect("checked above").downgrade(),
            self.io_clone(),
            dev_mode,
            additional_args,
            flags,
        );
        self.do_dispatch_script(event)
    }

    /// Dispatch a package event.
    pub fn dispatch_package_event(
        &self,
        event_name: &BStr,
        dev_mode: bool,
        local_repo: InstalledRepositoryInterfaceHandle,
        operations: Vec<std::rc::Rc<AnyOperation>>,
        operation: std::rc::Rc<AnyOperation>,
    ) -> anyhow::Result<i64> {
        let composer = self.composer();
        assert!(
            composer.is_full(),
            "This should only be reached with a fully loaded Composer"
        );

        let event = PackageEvent::new(
            event_name,
            composer.as_full().expect("checked above").downgrade(),
            self.io_clone(),
            dev_mode,
            local_repo,
            operations,
            operation,
        );
        self.do_dispatch_package(event)
    }

    /// Dispatch a installer event.
    pub fn dispatch_installer_event(
        &self,
        event_name: &BStr,
        dev_mode: bool,
        execute_operations: bool,
        transaction: std::rc::Rc<AnyTransaction>,
    ) -> anyhow::Result<i64> {
        let composer = self.composer();
        assert!(
            composer.is_full(),
            "This should only be reached with a fully loaded Composer"
        );

        let event = InstallerEvent::new(
            event_name,
            composer.as_full().expect("checked above").downgrade(),
            self.io_clone(),
            dev_mode,
            execute_operations,
            transaction,
        );
        self.do_dispatch_installer(event)
    }

    /// Triggers the listeners of an event.
    fn do_dispatch(&self, event: &std::rc::Rc<dyn EventInterface>) -> anyhow::Result<i64> {
        if boolval(&Platform::get_env("COMPOSER_DEBUG_EVENTS")) {
            // TODO(plugin): PackageEvent / CommandEvent / PreCommandRunEvent specialization
            // requires polymorphic dispatch; the simple Event branch is sufficient for now.
            let details: Option<BString> = None;
            self.io.write_error(bformat!(
                "Dispatching <info>{}</info>{} event",
                event.get_name(),
                details
                    .as_ref()
                    .map(|d| bformat!(" ({d})"))
                    .unwrap_or_default()
            ));
        }

        let listeners = self.get_listeners(&**event);

        self.push_event(&**event)?;

        let result = self.do_dispatch_body(event, listeners);

        // finally block
        self.pop_event();

        // PHP re-appends the autoloaders a listener prepended so that Composer loads its classes
        // first. Autoloaders only exist in the PHP worker, which re-prepends its own stub
        // autoloader after loading plugin code for the same reason.
        result
    }

    fn do_dispatch_body(
        &self,
        event: &std::rc::Rc<dyn EventInterface>,
        listeners: Vec<Callable>,
    ) -> anyhow::Result<i64> {
        // An event's name, arguments and flags are fixed at construction.
        let event_name = event.get_name().to_owned();
        let mut return_max = 0_i64;
        for callable in listeners {
            let mut r#return: i64 = 0;
            self.ensure_bin_dir_is_in_path()?;

            let mut additional_args = event.get_arguments().clone();
            let mut callable = callable;
            if let Callable::String(ref s) = callable
                && s.contains_str("@no_additional_args")
            {
                let replaced = preg_replace(php_regex!("{ ?@no_additional_args}"), "", s);
                callable = Callable::String(replaced);
                additional_args = Vec::new();
            }
            let formatted_event_name_with_args = bformat!(
                "{}{}",
                event_name.as_bstr(),
                if !additional_args.is_empty() {
                    bformat!(" ({})", implode(", ", &additional_args))
                } else {
                    BString::default()
                }
            );
            if !matches!(callable, Callable::String(_)) {
                self.make_autoloader(event, &callable)?;
                if !self.is_callable(&callable)? {
                    let (class_name, method_name) = match &callable {
                        Callable::ObjectMethod(object, method_name) => {
                            (object.get_class_name(), method_name.clone())
                        }
                        Callable::ArrayCallable(class_name, method_name) => {
                            (class_name.clone(), method_name.clone())
                        }
                        Callable::Closure(_) | Callable::String(_) => {
                            unreachable!("a closure is always callable")
                        }
                    };
                    return Err(RuntimeException::new(bformat!("Subscriber {class_name}::{method_name} for event {} is not callable, make sure the function is defined and public", event_name.as_bstr()))
                    .into());
                }
                let array_parts = match &callable {
                    Callable::ObjectMethod(object, method_name) => {
                        Some((object.get_class_name(), method_name.clone()))
                    }
                    Callable::ArrayCallable(class_name, method_name) => {
                        Some((class_name.clone(), method_name.clone()))
                    }
                    Callable::Closure(_) | Callable::String(_) => None,
                };
                if let Some((class_name, method_name)) = array_parts {
                    self.io.write_error_with_verbosity(
                        bformat!("> {formatted_event_name_with_args}: {class_name}->{method_name}"),
                        VERBOSE,
                    );
                }
                r#return = if self.call_listener(&callable, event)? {
                    1
                } else {
                    0
                };
            } else {
                match callable {
                    Callable::String(ref callable_str)
                        if self.is_composer_script(callable_str.as_ref()) =>
                    {
                        self.io.write_error_with_verbosity(
                            bformat!("> {formatted_event_name_with_args}: {callable_str}"),
                            VERBOSE,
                        );

                        if strpos(callable_str, "@composer ") == Some(0) {
                            // the script's own args are passed to the shell as is, but the additional args come from the command line so they must be escaped
                            let args = implode(
                                " ",
                                &additional_args
                                    .iter()
                                    .map(ProcessExecutor::escape)
                                    .collect::<Vec<_>>(),
                            );
                            let mut exec = substr(callable_str, strlen("@composer "), None);
                            if exec.contains_str("@additional_args") {
                                exec = str_replace("@additional_args", &args, &exec);
                            } else if !args.is_empty() {
                                exec = bformat!("{exec} {args}");
                            }
                            // COMPOSER_BINARY is a native executable, so it is run directly instead
                            // of being passed to a PHP interpreter.
                            let exec = bformat!(
                                "{} {exec}",
                                ProcessExecutor::escape(
                                    Platform::get_env("COMPOSER_BINARY").unwrap_or_default()
                                )
                            );
                            let exit_code = self.execute_tty(&exec)?;
                            if exit_code != 0 {
                                self.io.write_error_with_verbosity(
                                    bformat!("<error>Script {callable_str} handling the {} event returned with error code {}</error>", event_name.as_bstr(), exit_code.to_php_string()),
                                    QUIET,
                                );

                                return Err(ScriptExecutionException::new(
                                    bformat!("Error Output: {}", self.process.get_error_output()),
                                    exit_code,
                                )
                                .into());
                            }
                        } else {
                            // the fixed args are passed on as arguments of the referenced script, which escapes them, so they need to be unquoted
                            let mut script =
                                Self::split_script_args(substr(callable_str, 1, None).as_bstr());
                            let script_name = if script.is_empty() {
                                BString::default()
                            } else {
                                script.remove(0)
                            };

                            let mut args: Vec<BString> = Vec::new();
                            let mut alias_args: Vec<BString> = Vec::new();
                            let mut flags = event.get_flags().clone();
                            let script_alias_input =
                                flags.script_alias_input.clone().unwrap_or_default();
                            let has_additional_args =
                                script.iter().any(|arg| arg == "@additional_args");
                            for arg in script {
                                if arg == "@additional_args" {
                                    args.extend(additional_args.iter().cloned());
                                    alias_args.push(script_alias_input.clone());
                                } else {
                                    alias_args.push(ProcessExecutor::escape(&arg));
                                    args.push(arg);
                                }
                            }
                            if !has_additional_args {
                                args.extend(additional_args.iter().cloned());
                                alias_args.push(script_alias_input);
                            }
                            if flags.script_alias_input.is_some() {
                                flags.script_alias_input = Some(implode(" ", &alias_args));
                            }

                            if self
                                .get_listeners(&Event::new(
                                    script_name.clone(),
                                    Vec::new(),
                                    EventFlags::default(),
                                ))
                                .is_empty()
                            {
                                self.io.write_error_with_verbosity(
                                    bformat!("<warning>You made a reference to a non-existent script {callable_str}</warning>"),
                                    QUIET,
                                );
                            }

                            // TODO(plugin): reached only with a fully loaded Composer (script dispatch asserts full upstream).
                            let composer = self.composer();
                            let script_event = ScriptEvent::new(
                                script_name.clone(),
                                composer
                                    .as_full()
                                    .expect("script dispatch requires a fully loaded Composer")
                                    .downgrade(),
                                self.io_clone(),
                                // event.isDevMode() is only on InstallerEvent/ScriptEvent/PackageEvent
                                // TODO(plugin): proper dev_mode propagation when polymorphic event is supported
                                false,
                                args,
                                flags,
                            );
                            // TODO(plugin): script_event.set_originating_event(event.clone())
                            match self.dispatch(
                                Some(script_name.as_ref()),
                                Some(std::rc::Rc::new(script_event)),
                            ) {
                                Ok(v) => r#return = v,
                                Err(e) => {
                                    if e.is_instanceof::<ScriptExecutionException>() {
                                        self.io.write_error_with_verbosity(
                                            bformat!("<error>Script {callable_str} was called via {}</error>", event_name.as_bstr()),
                                            QUIET,
                                        );
                                    }
                                    return Err(e);
                                }
                            }
                        }
                    }
                    Callable::String(ref callable_str)
                        if self.is_php_script(callable_str.as_ref()) =>
                    {
                        let pos = strpos(callable_str, "::").unwrap_or(0) as i64;
                        let class_name = substr(callable_str, 0, Some(pos));
                        let method_name = substr(callable_str, pos + 2, None);

                        self.make_autoloader(event, &Callable::String(callable_str.clone()))?;
                        if !self
                            .php_runtime()
                            .class_exists(class_name.as_bstr(), true)?
                        {
                            self.io.write_error_with_verbosity(
                                bformat!("<warning>Class {class_name} is not autoloadable, can not call {} script</warning>", event_name.as_bstr()),
                                QUIET,
                            );
                            continue;
                        }
                        if !self.php_runtime().is_callable(callable_str.as_bstr())? {
                            self.io.write_error_with_verbosity(
                                bformat!("<warning>Method {callable_str} is not callable, can not call {} script</warning>", event_name.as_bstr()),
                                QUIET,
                            );
                            continue;
                        }

                        match self.execute_event_php_script(
                            class_name.as_ref(),
                            method_name.as_ref(),
                            event,
                        ) {
                            Ok(v) => {
                                r#return = if let PhpMixed::Bool(false) = v { 1 } else { 0 };
                            }
                            Err(e) => {
                                self.io.write_error_with_verbosity(
                                    bformat!("<error>Script {callable_str} handling the {} event terminated with an exception</error>", event_name.as_bstr()),
                                    QUIET,
                                );
                                return Err(e);
                            }
                        }
                    }
                    Callable::String(ref callable_str)
                        if self.is_command_class(callable_str.as_ref()) =>
                    {
                        let class_name = callable_str.clone();

                        self.make_autoloader(
                            event,
                            &Callable::ArrayCallable(callable_str.clone(), BString::from("run")),
                        )?;
                        if !self
                            .php_runtime()
                            .class_exists(class_name.as_bstr(), true)?
                        {
                            self.io.write_error_with_verbosity(
                                bformat!("<warning>Class {class_name} is not autoloadable, can not call {} script</warning>", event_name.as_bstr()),
                                QUIET,
                            );
                            continue;
                        }
                        if !self.php_runtime().is_a_class(
                            class_name.as_bstr(),
                            BStr::new("Symfony\\Component\\Console\\Command\\Command"),
                        )? {
                            self.io.write_error_with_verbosity(bformat!("<warning>Class {class_name} does not extend Symfony\\Component\\Console\\Command\\Command, can not call {} script</warning>", event_name.as_bstr()), QUIET);
                            continue;
                        }
                        if self.php_runtime().defined(
                            bformat!(
                                "Composer\\Script\\ScriptEvents::{}",
                                str_replace("-", "_", strtoupper(event_name.as_bstr()))
                            )
                            .as_bstr(),
                        )? {
                            self.io.write_error_with_verbosity(
                                bformat!("<warning>You cannot bind {} to a Command class, use a non-reserved name</warning>", event_name.as_bstr()),
                                QUIET,
                            );
                            continue;
                        }

                        let args = implode(
                            " ",
                            &additional_args
                                .iter()
                                .map(ProcessExecutor::escape)
                                .collect::<Vec<_>>(),
                        );
                        let string_input =
                            event.get_flags().script_alias_input.clone().unwrap_or(args);
                        let verbosity = if self.io.is_debug() {
                            output_interface::VERBOSITY_DEBUG
                        } else if self.io.is_very_verbose() {
                            output_interface::VERBOSITY_VERY_VERBOSE
                        } else if self.io.is_verbose() {
                            output_interface::VERBOSITY_VERBOSE
                        } else {
                            output_interface::VERBOSITY_NORMAL
                        };
                        let result = callable::run_command_script(
                            &self.php_runtime(),
                            class_name.as_bstr(),
                            event_name.as_bstr(),
                            verbosity,
                            self.io.is_decorated(),
                            string_input.as_bstr(),
                        )?;
                        if !result.output.is_empty() {
                            self.io.write_no_newline(&result.output);
                        }
                        if let Some(throw) = result.throw {
                            if result.caught {
                                self.io.write_error_with_verbosity(
                                    bformat!("<error>Script {callable_str} handling the {} event terminated with an exception</error>", event_name.as_bstr()),
                                    QUIET,
                                );
                            }
                            return Err(throw);
                        }
                        r#return = result
                            .status
                            .expect("the snippet reports a status whenever nothing was thrown");
                    }
                    Callable::String(callable_str) => {
                        if callable_str.is_empty() {
                            continue;
                        }

                        let args = implode(
                            " ",
                            &additional_args
                                .iter()
                                .map(ProcessExecutor::escape)
                                .collect::<Vec<_>>(),
                        );

                        // @putenv does not receive arguments
                        let mut exec = if strpos(&callable_str, "@putenv ") == Some(0) {
                            callable_str.clone()
                        } else if callable_str.contains_str("@additional_args") {
                            str_replace("@additional_args", &args, &callable_str)
                        } else {
                            bformat!(
                                "{callable_str}{}",
                                if args.is_empty() {
                                    BString::default()
                                } else {
                                    bformat!(" {args}")
                                }
                            )
                        };

                        if self.io.is_verbose() {
                            self.io
                                .write_error(bformat!("> {}: {exec}", event_name.as_bstr()));
                        } else if self.event_needs_to_output(&**event) {
                            self.io.write_error(bformat!("> {exec}"));
                        }

                        let possible_local_binaries = self
                            .composer
                            .upgrade()
                            .expect("Composer was dropped before EventDispatcher use")
                            .get_package()
                            .get_binaries();
                        if !possible_local_binaries.is_empty() {
                            for local_exec in possible_local_binaries.iter() {
                                if preg_is_match(
                                    bformat!("{{\\b{}$}}", preg_quote(&callable_str, None)),
                                    local_exec,
                                ) {
                                    let caller = BinaryInstaller::determine_binary_caller(
                                        path_from_bytes(local_exec),
                                    );
                                    exec = preg_replace(
                                        bformat!("{{^{}}}", preg_quote(&callable_str, None)),
                                        bformat!("{caller} {local_exec}"),
                                        &exec,
                                    );
                                    break;
                                }
                            }
                        }

                        if strpos(&exec, "@putenv ") == Some(0) {
                            if strpos(&exec, "=").is_none() {
                                Platform::clear_env(substr(&exec, 8, None))?;
                            } else {
                                let parts = explode_with_limit("=", substr(&exec, 8, None), 2);
                                Platform::put_env(&parts[0], &parts[1])?;
                            }

                            continue;
                        }
                        if strpos(&exec, "@php ") == Some(0) {
                            let mut path_and_args = substr(&exec, 5, None);
                            if Platform::is_windows() {
                                path_and_args = preg_replace_callback(
                                    php_regex!("{^\\S+}"),
                                    |m| Ok(str_replace("/", "\\", m.get(0).unwrap())),
                                    &path_and_args,
                                )
                                .expect("the replacement callback cannot fail");
                            }
                            // match somename (not in quote, and not a qualified path) and if it is not a valid path from CWD then try to find it
                            // in $PATH. This allows support for `@php foo` where foo is a binary name found in PATH but not an actual relative path
                            if let Some(m) =
                                preg_match(php_regex!("{^[^\\'\"\\s/\\\\]+}"), &path_and_args)
                            {
                                let m0 = m.get(0).unwrap_or_default();
                                if !file_exists(path_from_bytes(m0)) {
                                    let finder = ExecutableFinder::new();
                                    if let Some(path_to_exec) = finder.find(m0, None, &[]) {
                                        let mut path_to_exec = path_to_exec;
                                        if Platform::is_windows() {
                                            let exec_without_ext = preg_replace(
                                                php_regex!("{\\.(exe|bat|cmd|com)$}i"),
                                                "",
                                                &path_to_exec,
                                            );
                                            // prefer non-extension file if it exists when executing with PHP
                                            if file_exists(path_from_bytes(&exec_without_ext)) {
                                                path_to_exec = exec_without_ext;
                                            }
                                        }
                                        path_and_args = bformat!(
                                            "{path_to_exec}{}",
                                            substr(&path_and_args, strlen(m0), None)
                                        );
                                    }
                                }
                            }
                            exec = bformat!("{} {path_and_args}", self.get_php_exec_command()?);
                        } else {
                            let finder = PhpExecutableFinder::new();
                            let php_path = finder.find(false);
                            if let Some(ref pp) = php_path {
                                Platform::put_env("PHP_BINARY", pp)?;
                            }

                            if Platform::is_windows() {
                                exec = preg_replace_callback(
                                    php_regex!("{^\\S+}"),
                                    |m| Ok(str_replace("/", "\\", m.get(0).unwrap())),
                                    &exec,
                                )
                                .expect("the replacement callback cannot fail");
                            }
                        }

                        // if composer is being executed, make sure it runs the expected composer from current path
                        // resolution, even if bin-dir contains composer too because the project requires composer/composer
                        // see https://github.com/composer/composer/issues/8748
                        if strpos(&exec, "composer ") == Some(0) {
                            // COMPOSER_BINARY is a native executable, so it is run directly instead
                            // of being passed to a PHP interpreter.
                            exec = bformat!(
                                "{}{}",
                                ProcessExecutor::escape(
                                    Platform::get_env("COMPOSER_BINARY").unwrap_or_default()
                                ),
                                substr(&exec, 8, None)
                            );
                        }

                        let exit_code = self.execute_tty(&exec)?;
                        if exit_code != 0 {
                            self.io.write_error_with_verbosity(
                                bformat!("<error>Script {callable_str} handling the {} event returned with error code {}</error>", event_name.as_bstr(), exit_code.to_php_string()),
                                QUIET,
                            );

                            return Err(ScriptExecutionException::new(
                                bformat!("Error Output: {}", self.process.get_error_output()),
                                exit_code,
                            )
                            .into());
                        }
                    }
                    _ => unreachable!("every non-string callable is dispatched above"),
                }
            }

            return_max = std::cmp::max(return_max, r#return);

            if event.is_propagation_stopped()? {
                break;
            }
        }
        Ok(return_max)
    }

    fn do_dispatch_script(&self, event: ScriptEvent) -> anyhow::Result<i64> {
        self.do_dispatch(&(std::rc::Rc::new(event) as std::rc::Rc<dyn EventInterface>))
    }

    fn do_dispatch_package(&self, event: PackageEvent) -> anyhow::Result<i64> {
        self.do_dispatch(&(std::rc::Rc::new(event) as std::rc::Rc<dyn EventInterface>))
    }

    fn do_dispatch_installer(&self, event: InstallerEvent) -> anyhow::Result<i64> {
        self.do_dispatch(&(std::rc::Rc::new(event) as std::rc::Rc<dyn EventInterface>))
    }

    fn execute_tty(&self, exec: &BString) -> anyhow::Result<i64> {
        if self.io.is_interactive() {
            return self.process.execute_tty(exec, None);
        }

        self.process
            .execute(exec, ProcessExecutor::FORWARD_OUTPUT, None)
    }

    fn get_php_exec_command(&self) -> anyhow::Result<BString> {
        let finder = PhpExecutableFinder::new();
        let php_path = finder.find(false);
        let php_path = match php_path {
            Some(p) => p,
            None => {
                return Err(RuntimeException::new(BString::from(
                    "Failed to locate PHP binary to execute ",
                ))
                .into());
            }
        };
        let php_args = finder.find_arguments();
        let php_args = if !php_args.is_empty() {
            bformat!(" {}", implode(" ", &php_args))
        } else {
            BString::default()
        };
        let allow_url_fopen_flag = bformat!(
            " -d allow_url_fopen={}",
            ProcessExecutor::escape(ini_get("allow_url_fopen").unwrap_or_default())
        );
        let disable_functions_flag = bformat!(
            " -d disable_functions={}",
            ProcessExecutor::escape(ini_get("disable_functions").unwrap_or_default())
        );
        let memory_limit_flag = bformat!(
            " -d memory_limit={}",
            ProcessExecutor::escape(ini_get("memory_limit").unwrap_or_default())
        );

        Ok(bformat!(
            "{}{php_args}{allow_url_fopen_flag}{disable_functions_flag}{memory_limit_flag}",
            ProcessExecutor::escape(&php_path)
        ))
    }

    fn execute_event_php_script(
        &self,
        class_name: &BStr,
        method_name: &BStr,
        event: &std::rc::Rc<dyn EventInterface>,
    ) -> anyhow::Result<PhpMixed> {
        let event_name = event.get_name().to_owned();
        if self.io.is_verbose() {
            self.io
                .write_error(bformat!("> {event_name}: {class_name}::{method_name}"));
        } else if self.event_needs_to_output(&**event) {
            self.io
                .write_error(bformat!("> {class_name}::{method_name}"));
        }

        callable::call_static_with_event(&self.php_runtime(), class_name, method_name, event)
    }

    fn event_needs_to_output(&self, event: &dyn EventInterface) -> bool {
        // do not output the command being run when using `composer exec` as it is fairly obvious the user is running it
        if event.get_name() == "__exec_command" {
            return false;
        }

        // do not output the command being run when using `composer <script-name>` as it is also fairly obvious the user is running it
        if event.get_flags().script_alias_input.is_some() {
            return false;
        }

        true
    }

    /// Add a listener for a particular event
    pub fn add_listener(&self, event_name: &BStr, listener: Callable, priority: i64) {
        self.listeners.update(|listeners| {
            std::rc::Rc::make_mut(listeners)
                .entry(event_name.to_owned())
                .or_default()
                .entry(priority)
                .or_default()
                .push(listener);
        });
    }

    /// PHP's parameter is `callable|object`; every caller in Composer and its test suite
    /// passes an object, so the parameter is narrowed to the object half of an array callable.
    /// Of PHP's two match conditions only `$candidate[0] === $listener` can fire for such an
    /// object.
    pub fn remove_listener(&self, listener: &dyn CallableObject) {
        self.listeners.update(|all| {
            for priorities in std::rc::Rc::make_mut(all).values_mut() {
                for listeners in priorities.values_mut() {
                    listeners.retain(|candidate| match candidate {
                        Callable::ObjectMethod(object, _) => !object.is_same_object(listener),
                        _ => true,
                    });
                }
            }
        });
    }

    /// Adds object methods as listeners for the events in getSubscribedEvents
    pub fn add_subscriber(&self, subscriber: &dyn EventSubscriberInterface) -> anyhow::Result<()> {
        for (event_name, params) in subscriber.get_subscribed_events()? {
            match params {
                SubscribedEventEntry::Method(method) => {
                    self.add_listener(
                        event_name.as_ref(),
                        Callable::ObjectMethod(subscriber.as_callable_object(), method),
                        0,
                    );
                }
                SubscribedEventEntry::MethodWithPriority(method, priority) => {
                    self.add_listener(
                        event_name.as_ref(),
                        Callable::ObjectMethod(subscriber.as_callable_object(), method),
                        priority.unwrap_or(0),
                    );
                }
                SubscribedEventEntry::Methods(listeners) => {
                    for (method, priority) in listeners {
                        self.add_listener(
                            event_name.as_ref(),
                            Callable::ObjectMethod(subscriber.as_callable_object(), method),
                            priority.unwrap_or(0),
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// Retrieves all listeners for a given event
    fn get_listeners(&self, event: &dyn EventInterface) -> Vec<Callable> {
        // For testing only: a test may override this method, mirroring PHPUnit's
        // `onlyMethods(['getListeners'])`.
        if let Some(override_cb) = self.get_listeners_override.cloned() {
            return override_cb.0(event);
        }

        let script_listeners: Vec<Callable> = if self.run_scripts.cloned() {
            self.get_script_listeners(event)
        } else {
            Vec::new()
        };

        let name = event.get_name().to_owned();
        self.listeners.update(|all| {
            if !all
                .get(&name)
                .map(|m| m.contains_key(&0_i64))
                .unwrap_or(false)
            {
                std::rc::Rc::make_mut(all)
                    .entry(name.clone())
                    .or_default()
                    .insert(0, Vec::new());
            }
            if let Some(priorities) = std::rc::Rc::make_mut(all).get_mut(&name) {
                krsort(priorities);
            }
        });

        let listeners = self.listeners.cloned();
        let mut script_listeners = Some(script_listeners);
        let mut result: Vec<Callable> = Vec::new();
        if let Some(priorities) = listeners.get(&name) {
            for (priority, list) in priorities {
                result.extend(list.iter().cloned());
                if *priority == 0 {
                    result.extend(script_listeners.take().expect("priorities are unique"));
                }
            }
        }
        result
    }

    /// Checks if an event has listeners registered
    pub fn has_event_listeners(&self, event: &dyn EventInterface) -> bool {
        let listeners = self.get_listeners(event);

        !listeners.is_empty()
    }

    /// Finds all listeners defined as scripts in the package
    fn get_script_listeners(&self, event: &dyn EventInterface) -> Vec<Callable> {
        let composer = self.composer();
        let package = composer.get_package();
        let scripts = package.get_scripts();

        let event_scripts: Vec<BString> = match scripts.get(event.get_name()) {
            Some(v) if !v.is_empty() => v.clone(),
            _ => return Vec::new(),
        };

        if self.skip_scripts.iter().any(|s| s == event.get_name()) {
            self.io.write_error_with_verbosity(
                bformat!(
                    "Skipped script listeners for <info>{}</info> because of COMPOSER_SKIP_SCRIPTS",
                    event.get_name()
                ),
                VERBOSE,
            );

            return Vec::new();
        }

        // PHP returns the array of script strings; convert each to Callable::String
        event_scripts.into_iter().map(Callable::String).collect()
    }

    /// Checks if string given references a class path and method
    fn is_php_script(&self, callable: &BStr) -> bool {
        strpos(callable, " ").is_none() && strpos(callable, "::").is_some()
    }

    /// Checks if string given references a command class
    fn is_command_class(&self, callable: &BStr) -> bool {
        callable.contains_str("\\")
            && !callable.contains_str(" ")
            && callable.ends_with_str("Command")
    }

    /// Splits on whitespace, keeping quoted parts together and unquoting them
    fn split_script_args(command: &BStr) -> Vec<BString> {
        preg_match_all(
            php_regex!(r#"{(?:[^\s"']+|"[^"]*"|'[^']*'|["'])+}"#),
            command,
        )
        .map(|token| {
            preg_replace_callback(
                php_regex!(r#"{"([^"]*)"|'([^']*)'}"#),
                |m| Ok(BString::from(m.get(1).or(m.get(2)).unwrap_or_default())),
                token.get(0).unwrap_or_default(),
            )
            .expect("the replacement callback cannot fail")
        })
        .collect()
    }

    /// Checks if string given references a composer run-script
    fn is_composer_script(&self, callable: &BStr) -> bool {
        callable.starts_with_str("@")
            && !callable.starts_with_str("@php ")
            && !callable.starts_with_str("@putenv ")
    }

    /// Push an event to the stack of active event
    fn push_event(&self, event: &dyn EventInterface) -> anyhow::Result<i64> {
        let event_name = event.get_name().to_owned();
        if self.event_stack.cloned().iter().any(|n| n == &event_name) {
            return Err(RuntimeException::new(bformat!(
                "Circular call to script handler '{event_name}' detected"
            ))
            .into());
        }

        Ok(self
            .event_stack
            .update(|stack| array_push(std::rc::Rc::make_mut(stack), event_name)))
    }

    /// Pops the active event from the stack
    fn pop_event(&self) -> Option<BString> {
        self.event_stack
            .update(|stack| array_pop(std::rc::Rc::make_mut(stack)))
    }

    fn ensure_bin_dir_is_in_path(&self) -> anyhow::Result<()> {
        let mut path_env = "PATH";

        // checking if only Path and not PATH is set then we probably need to update the Path env
        // on Windows getenv is case-insensitive so we cannot check it via Platform::getEnv and
        // we need to check in $_SERVER directly
        // TODO(plugin): $_SERVER super-global access not available — approximate via Platform.
        if Platform::get_env(path_env).is_none() && Platform::get_env("Path").is_some() {
            path_env = "Path";
        }

        // add the bin dir to the PATH to make local binaries of deps usable in scripts
        let bin_dir = self.composer().get_config().get_path("bin-dir")?;
        let bin_dir = std::path::PathBuf::from(path_from_bytes(&bin_dir));
        if is_dir(&bin_dir) {
            let bin_dir = realpath(&bin_dir).unwrap_or(bin_dir);
            let path_value = Platform::get_env(path_env).unwrap_or_default();
            let path_value = os_str_from_bytes(&path_value);
            if !std::env::split_paths(path_value).any(|dir| dir == bin_dir) {
                let path_value = std::env::join_paths(
                    std::iter::once(bin_dir).chain(std::env::split_paths(path_value)),
                )
                .expect("bin-dir holds no path separator");
                Platform::put_env(path_env, path_to_bytes(&path_value))?;
            }
        }
        Ok(())
    }

    fn make_autoloader(
        &self,
        event: &std::rc::Rc<dyn EventInterface>,
        callable: &Callable,
    ) -> anyhow::Result<()> {
        let composer = self.composer();
        let Some(composer) = composer.as_full() else {
            return Ok(());
        };

        let callable_key = match callable {
            Callable::String(callable_str) => callable_str.clone(),
            Callable::ArrayCallable(class, method) => bformat!("{class}::{method}"),
            // PHP: get_class($callable[0]).'::'.$callable[1] — the object half's runtime class.
            Callable::ObjectMethod(object, method) => {
                bformat!("{}::{method}", object.get_class_name())
            }
            Callable::Closure(_) => BString::from("closure"),
        };
        if self.previous_listeners.cloned().contains_key(&callable_key) {
            return Ok(());
        }
        self.previous_listeners.update(|previous| {
            std::rc::Rc::make_mut(previous).insert(callable_key, true);
        });

        let package = composer.get_package().clone();
        let repository_manager = composer.get_repository_manager();
        let local_repository = repository_manager.get_local_repository();
        let packages = local_repository.get_canonical_packages()?;
        let generator = composer.get_autoload_generator();
        let mut hash_input = implode(
            ",",
            &packages
                .iter()
                .map(|p| bformat!("{}/{}", p.get_name(), p.get_version()))
                .collect::<Vec<_>>(),
        );
        let dev_mode = if let Some(event) = event.as_script_event() {
            Some(event.is_dev_mode())
        } else if let Some(event) = event.as_package_event() {
            Some(event.is_dev_mode())
        } else {
            event.as_installer_event().map(InstallerEvent::is_dev_mode)
        };
        if let Some(dev_mode) = dev_mode {
            generator.set_dev_mode(dev_mode);
            if dev_mode {
                hash_input.extend_from_slice(b"/dev");
            }
        }
        let hash = hash("sha256", &hash_input);

        if self.previous_hash.cloned().as_ref() == Some(&hash) {
            return Ok(());
        }

        self.previous_hash.set(Some(hash));

        let installation_manager = composer.get_installation_manager();
        let package_map =
            generator.build_package_map(installation_manager.clone(), package.clone(), packages)?;
        let map = generator.parse_autoloads(package_map, package, PhpMixed::Bool(false));

        if let Some(loader) = self.loader.cloned() {
            ClassLoader::unregister(&loader);
        }

        let vendor_dir = composer.get_config().get_path("vendor-dir")?;
        let loader = generator.create_loader(&map, Some(vendor_dir))?;
        ClassLoader::register(&loader, false);
        self.loader.set(Some(loader));
        Ok(())
    }

    /// PHP: `is_callable($callable)` for a callable that is not a string.
    fn is_callable(&self, callable: &Callable) -> anyhow::Result<bool> {
        match callable {
            Callable::Closure(_) => Ok(true),
            Callable::ObjectMethod(object, method_name) => {
                object.is_callable_method(method_name.as_bstr())
            }
            Callable::ArrayCallable(class_name, method_name) => self
                .php_runtime()
                .is_callable(bformat!("{class_name}::{method_name}").as_bstr()),
            Callable::String(_) => unreachable!("string callables are dispatched separately"),
        }
    }

    /// PHP: `false === $callable($event)` for a callable that is not a string.
    fn call_listener(
        &self,
        callable: &Callable,
        event: &std::rc::Rc<dyn EventInterface>,
    ) -> anyhow::Result<bool> {
        match callable {
            Callable::Closure(closure) => Ok(matches!(closure(&**event), PhpMixed::Bool(false))),
            Callable::ObjectMethod(object, method_name) => {
                object.call_method_with_event(method_name.as_bstr(), event)
            }
            Callable::ArrayCallable(class_name, method_name) => Ok(matches!(
                callable::call_static_with_event(
                    &self.php_runtime(),
                    class_name.as_bstr(),
                    method_name.as_bstr(),
                    event,
                )?,
                PhpMixed::Bool(false)
            )),
            Callable::String(_) => unreachable!("string callables are dispatched separately"),
        }
    }

    fn php_runtime(&self) -> PhpRuntime {
        PhpRuntime::new(self.composer().get_config())
    }

    fn io_clone(&self) -> std::rc::Rc<dyn IOInterface> {
        self.io.clone()
    }

    fn composer(&self) -> PartialComposerHandle {
        self.composer
            .upgrade()
            .expect("EventDispatcher must lives longer than Composer")
    }
}

// Composer's PartialComposer::setEventDispatcher() accepts any EventDispatcher subclass, so plugins
// may swap in a replacement. The interface captures the methods reached through Composer's accessor
// and through the `Rc<dyn EventDispatcherInterface>` references fed from it.
pub trait EventDispatcherInterface: std::fmt::Debug {
    fn dispatch(
        &self,
        event_name: Option<&BStr>,
        event: Option<std::rc::Rc<dyn EventInterface>>,
    ) -> anyhow::Result<i64>;
    fn dispatch_script(
        &self,
        event_name: &BStr,
        dev_mode: bool,
        additional_args: Vec<BString>,
        flags: EventFlags,
    ) -> anyhow::Result<i64>;
    fn dispatch_installer_event(
        &self,
        event_name: &BStr,
        dev_mode: bool,
        execute_operations: bool,
        transaction: std::rc::Rc<AnyTransaction>,
    ) -> anyhow::Result<i64>;
    fn add_listener(&self, event_name: &BStr, listener: Callable, priority: i64);
    fn add_subscriber(&self, subscriber: &dyn EventSubscriberInterface) -> anyhow::Result<()>;
    fn remove_listener(&self, listener: &dyn CallableObject);
    fn has_event_listeners(&self, event: &dyn EventInterface) -> bool;
}

impl EventDispatcherInterface for EventDispatcher {
    fn dispatch(
        &self,
        event_name: Option<&BStr>,
        event: Option<std::rc::Rc<dyn EventInterface>>,
    ) -> anyhow::Result<i64> {
        self.dispatch(event_name, event)
    }

    fn dispatch_script(
        &self,
        event_name: &BStr,
        dev_mode: bool,
        additional_args: Vec<BString>,
        flags: EventFlags,
    ) -> anyhow::Result<i64> {
        self.dispatch_script(event_name, dev_mode, additional_args, flags)
    }

    fn dispatch_installer_event(
        &self,
        event_name: &BStr,
        dev_mode: bool,
        execute_operations: bool,
        transaction: std::rc::Rc<AnyTransaction>,
    ) -> anyhow::Result<i64> {
        self.dispatch_installer_event(event_name, dev_mode, execute_operations, transaction)
    }

    fn add_listener(&self, event_name: &BStr, listener: Callable, priority: i64) {
        self.add_listener(event_name, listener, priority);
    }

    fn add_subscriber(&self, subscriber: &dyn EventSubscriberInterface) -> anyhow::Result<()> {
        self.add_subscriber(subscriber)
    }

    fn remove_listener(&self, listener: &dyn CallableObject) {
        self.remove_listener(listener);
    }

    fn has_event_listeners(&self, event: &dyn EventInterface) -> bool {
        self.has_event_listeners(event)
    }
}
