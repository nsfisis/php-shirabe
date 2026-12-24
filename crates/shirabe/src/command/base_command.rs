//! ref: composer/src/Composer/Command/BaseCommand.php sha1:560293f31955f80bc3d133709d8338ea257f7ec9
//! ref: composer/vendor/symfony/console/Command/Command.php sha1:ff5e9f0b654e88fe02d8b81db7b1c7d6f1be8330

use crate::advisory::{AuditConfig, Auditor};
use crate::composer::PartialComposerHandle;
use crate::config::Config;
use crate::console::Application;
use crate::console::input::{InputArgument, InputDefinitionItem, InputOption};
use crate::factory::{DisablePlugins, Factory, LocalConfigInput};
use crate::filter::platform_requirement_filter::{
    PlatformRequirementFilterFactory, PlatformRequirementFilterInterface,
};
use crate::io::{ConsoleIO, IOInterface, IOInterfaceWrite, NullIO};
use crate::package::version::VersionParser;
use crate::plugin::{PluginEvents, PreCommandRunEvent};
use crate::policy::{
    CooldownPolicyConfig, ListPolicyConfig as _, PolicyConfig, list_policy_config,
};
use crate::util::Platform;
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    InvalidArgumentException, LogicException, PhpClass, PhpMixed, RuntimeException, ToPhpString,
    UnexpectedValueException, bformat, boolval, count, explode, implode, in_array_strict,
};
use shirabe_symfony_console::Terminal;
use shirabe_symfony_console::command::{Command, CommandData, SetDefinitionArg};
use shirabe_symfony_console::helper::{Cell, Table, TableSeparator};
use shirabe_symfony_console::input::{
    ArgumentName, InputInterface, InputInterfaceByName, InputValue,
};
use shirabe_symfony_console::output::OutputInterface;

pub const SUCCESS: i64 = 0;
pub const FAILURE: i64 = 1;
pub const INVALID: i64 = 2;

/// The base-class state shared by all Composer commands: the embedded Symfony command
/// state plus the lazily-resolved Composer instance and IO.
#[derive(Debug)]
pub struct BaseCommandData {
    inner: CommandData,
    composer: std::cell::RefCell<Option<PartialComposerHandle>>,
    io: std::cell::RefCell<Option<std::rc::Rc<dyn IOInterface>>>,
    /// The definition entries that were registered through the Composer-typed
    /// InputArgument/InputOption (which carry the suggested-values backport). PHP checks
    /// `$definition->getArgument($name) instanceof Composer\Console\Input\InputArgument`; in
    /// this port `set_definition` converts the entries to the Symfony types for storage, so
    /// the Composer-typedness is tracked by name in these side maps instead.
    composer_arguments: std::cell::RefCell<IndexMap<bstr::BString, std::rc::Rc<InputArgument>>>,
    composer_options: std::cell::RefCell<IndexMap<bstr::BString, std::rc::Rc<InputOption>>>,
}

impl BaseCommandData {
    pub fn new(name: Option<bstr::BString>) -> Self {
        BaseCommandData {
            inner: CommandData::new(name),
            composer: std::cell::RefCell::new(None),
            io: std::cell::RefCell::new(None),
            composer_arguments: std::cell::RefCell::new(IndexMap::new()),
            composer_options: std::cell::RefCell::new(IndexMap::new()),
        }
    }

    /// Access to the embedded Symfony command state, used by the Composer-typed definition
    /// builders to forward to `CommandData`'s Symfony-typed entry points. `CommandData` is
    /// interior-mutable, so a shared reference is enough.
    fn command_data(&self) -> &CommandData {
        &self.inner
    }
}

/// \Composer\Composer\Command\BaseCommand — the Composer additions on top of the Symfony
/// `Command` trait. The Symfony state methods are inherited from the [`Command`] supertrait;
/// only the Composer-specific behavior and the Composer-typed definition builders live here.
pub trait BaseCommand: Command + std::any::Any {
    /// Access to the embedded base-command state. Each command returns
    /// `&self.base_command_data`; the definition builders and the completion dispatch below
    /// go through it.
    fn base_command_data(&self) -> &BaseCommandData;

    /// Access to the embedded Symfony command state, forwarding to `CommandData`'s
    /// Symfony-typed entry points.
    fn command_data(&self) -> &CommandData {
        self.base_command_data().command_data()
    }

    /// Sets the definition from Composer-typed argument/option instances.
    fn set_definition(&self, definition: &[InputDefinitionItem]) -> &Self
    where
        Self: Sized,
    {
        let data = self.base_command_data();
        // PHP replaces the whole definition, so the Composer-typed side maps follow suit.
        data.composer_arguments.borrow_mut().clear();
        data.composer_options.borrow_mut().clear();
        for item in definition {
            match item {
                InputDefinitionItem::Argument(argument) => {
                    data.composer_arguments
                        .borrow_mut()
                        .insert(argument.get_name(), argument.clone());
                }
                InputDefinitionItem::Option(option) => {
                    data.composer_options
                        .borrow_mut()
                        .insert(option.get_name(), option.clone());
                }
            }
        }
        let items = definition
            .iter()
            .map(|item| item.to_definition_item())
            .collect();
        self.command_data()
            .set_definition(SetDefinitionArg::Array(items));
        self
    }

    fn add_argument(
        &self,
        name: impl AsRef<[u8]>,
        mode: Option<i64>,
        description: &BStr,
        default: InputValue,
    ) -> &Self
    where
        Self: Sized,
    {
        self.command_data()
            .add_argument(name, mode, description, default)
            .expect("command argument definitions in configure() are statically valid");
        self
    }

    fn add_option(
        &self,
        name: impl AsRef<[u8]>,
        shortcut: Option<&bstr::BStr>,
        mode: Option<i64>,
        description: &BStr,
        default: InputValue,
    ) -> &Self
    where
        Self: Sized,
    {
        self.command_data()
            .add_option(name, shortcut, mode, description, default)
            .expect("command option definitions in configure() are statically valid");
        self
    }

    /// Whether this command is the self-update command (disables plugins/scripts).
    fn is_self_update_command(&self) -> bool {
        false
    }

    /// Whether or not this command is meant to call another command.
    fn is_proxy_command(&self) -> bool {
        false
    }

    /// Retrieves the default Composer\Composer instance or throws
    fn require_composer(
        &self,
        disable_plugins: Option<bool>,
        disable_scripts: Option<bool>,
    ) -> anyhow::Result<PartialComposerHandle>;

    /// Retrieves the default Composer\Composer instance or null
    fn try_composer(
        &self,
        disable_plugins: Option<bool>,
        disable_scripts: Option<bool>,
    ) -> Option<PartialComposerHandle>;

    fn set_composer(&self, composer: PartialComposerHandle);

    /// Removes the cached composer instance
    fn reset_composer(&self) -> anyhow::Result<()>;

    fn get_io(&self) -> std::rc::Rc<dyn IOInterface>;

    fn set_io(&self, io: std::rc::Rc<dyn IOInterface>);

    /// Calls {@see Factory::create()} with the given arguments, taking into account flags and default states for disabling scripts and plugins
    fn create_composer_instance(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        io: std::rc::Rc<dyn IOInterface>,
        config: Option<IndexMap<BString, PhpMixed>>,
        disable_plugins: bool,
        disable_scripts: Option<bool>,
    ) -> anyhow::Result<PartialComposerHandle>;

    /// Returns preferSource and preferDist values based on the configuration.
    fn get_preferred_install_options(
        &self,
        config: &Config,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        keep_vcs_requires_prefer_source: bool,
    ) -> anyhow::Result<(bool, bool)>;

    fn get_platform_requirement_filter(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
    ) -> anyhow::Result<std::rc::Rc<dyn PlatformRequirementFilterInterface>>;

    fn format_requirements(
        &self,
        requirements: Vec<BString>,
    ) -> anyhow::Result<IndexMap<BString, BString>>;

    fn normalize_requirements(
        &self,
        requirements: Vec<BString>,
    ) -> anyhow::Result<Vec<IndexMap<BString, BString>>>;

    fn render_table(
        &self,
        table: Vec<Vec<BString>>,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
    ) -> anyhow::Result<()>;

    fn get_terminal_width(&self) -> i64;

    fn get_audit_format(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        opt_name: &BStr,
    ) -> anyhow::Result<BString>;

    /// Creates a PolicyConfig from the Config object, applying --no-blocking / --no-security-blocking / --no-cooldown overrides.
    fn create_policy_config(
        &self,
        config: &Config,
        input: Option<std::rc::Rc<std::cell::RefCell<dyn InputInterface>>>,
    ) -> anyhow::Result<PolicyConfig>;

    /// The cooldown policy that would block during an update, to apply when picking versions, or null when none applies.
    fn get_blocking_cooldown_policy(
        &self,
        config: &Config,
        input: Option<std::rc::Rc<std::cell::RefCell<dyn InputInterface>>>,
    ) -> anyhow::Result<Option<CooldownPolicyConfig>> {
        let policy_config = self.create_policy_config(config, input)?;
        if policy_config.enabled
            && policy_config
                .cooldown
                .should_block(list_policy_config::BLOCK_SCOPE_UPDATE)
        {
            return Ok(Some(policy_config.cooldown));
        }

        Ok(None)
    }

    /// Creates an AuditConfig from the input options.
    fn create_audit_config(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
    ) -> anyhow::Result<AuditConfig>;
}

/// Forwards every Composer-specific `BaseCommand` method that no command overrides to an
/// embedded field. Each command invokes this once inside its `impl BaseCommand` block,
/// alongside its hand-written `command_data_mut` (and any overridden behavior hooks). The
/// single argument names the field to forward to (always `base_command_data`).
#[macro_export]
macro_rules! delegate_base_command_trait_impls_to_inner {
    ($field:ident) => {
        shirabe_symfony_console::delegate_to_inner!($field, fn require_composer(&self, disable_plugins: Option<bool>, disable_scripts: Option<bool>) -> anyhow::Result<$crate::composer::PartialComposerHandle>);
        shirabe_symfony_console::delegate_to_inner!($field, fn try_composer(&self, disable_plugins: Option<bool>, disable_scripts: Option<bool>) -> Option<$crate::composer::PartialComposerHandle>);
        shirabe_symfony_console::delegate_to_inner!($field, fn set_composer(&self, composer: $crate::composer::PartialComposerHandle));
        shirabe_symfony_console::delegate_to_inner!($field, fn reset_composer(&self) -> anyhow::Result<()>);
        shirabe_symfony_console::delegate_to_inner!($field, fn get_io(&self) -> std::rc::Rc<dyn $crate::io::IOInterface>);
        shirabe_symfony_console::delegate_to_inner!($field, fn set_io(&self, io: std::rc::Rc<dyn $crate::io::IOInterface>));
        shirabe_symfony_console::delegate_to_inner!($field, fn create_composer_instance(&self, input: std::rc::Rc<std::cell::RefCell<dyn shirabe_symfony_console::input::InputInterface>>, io: std::rc::Rc<dyn $crate::io::IOInterface>, config: Option<indexmap::IndexMap<bstr::BString, shirabe_php_shim::PhpMixed>>, disable_plugins: bool, disable_scripts: Option<bool>) -> anyhow::Result<$crate::composer::PartialComposerHandle>);
        shirabe_symfony_console::delegate_to_inner!($field, fn get_preferred_install_options(&self, config: &$crate::config::Config, input: std::rc::Rc<std::cell::RefCell<dyn shirabe_symfony_console::input::InputInterface>>, keep_vcs_requires_prefer_source: bool) -> anyhow::Result<(bool, bool)>);
        shirabe_symfony_console::delegate_to_inner!($field, fn get_platform_requirement_filter(&self, input: std::rc::Rc<std::cell::RefCell<dyn shirabe_symfony_console::input::InputInterface>>) -> anyhow::Result<std::rc::Rc<dyn $crate::filter::platform_requirement_filter::PlatformRequirementFilterInterface>>);
        shirabe_symfony_console::delegate_to_inner!($field, fn format_requirements(&self, requirements: Vec<bstr::BString>) -> anyhow::Result<indexmap::IndexMap<bstr::BString, bstr::BString>>);
        shirabe_symfony_console::delegate_to_inner!($field, fn normalize_requirements(&self, requirements: Vec<bstr::BString>) -> anyhow::Result<Vec<indexmap::IndexMap<bstr::BString, bstr::BString>>>);
        shirabe_symfony_console::delegate_to_inner!($field, fn render_table(&self, table: Vec<Vec<bstr::BString>>, output: std::rc::Rc<std::cell::RefCell<dyn shirabe_symfony_console::output::OutputInterface>>) -> anyhow::Result<()>);
        shirabe_symfony_console::delegate_to_inner!($field, fn get_terminal_width(&self) -> i64);
        shirabe_symfony_console::delegate_to_inner!($field, fn get_audit_format(&self, input: std::rc::Rc<std::cell::RefCell<dyn shirabe_symfony_console::input::InputInterface>>, opt_name: &bstr::BStr) -> anyhow::Result<bstr::BString>);
        shirabe_symfony_console::delegate_to_inner!($field, fn create_policy_config(&self, config: &$crate::config::Config, input: Option<std::rc::Rc<std::cell::RefCell<dyn shirabe_symfony_console::input::InputInterface>>>) -> anyhow::Result<$crate::policy::PolicyConfig>);
        shirabe_symfony_console::delegate_to_inner!($field, fn create_audit_config(&self, input: std::rc::Rc<std::cell::RefCell<dyn shirabe_symfony_console::input::InputInterface>>) -> anyhow::Result<$crate::advisory::AuditConfig>);
    };
}

#[async_trait::async_trait(?Send)]
impl Command for BaseCommandData {
    shirabe_symfony_console::delegate_command_trait_impls_to_inner!(inner);
}

impl PhpClass for BaseCommandData {
    fn php_class_name(&self) -> &BStr {
        panic!(
            "php_class_name called on the state of the abstract BaseCommand; concrete commands supply their class name"
        );
    }
}

impl BaseCommand for BaseCommandData {
    fn base_command_data(&self) -> &BaseCommandData {
        self
    }

    fn require_composer(
        &self,
        disable_plugins: Option<bool>,
        disable_scripts: Option<bool>,
    ) -> anyhow::Result<PartialComposerHandle> {
        if self.composer.borrow().is_none() {
            let application = self.get_application();
            let Some(application) = application else {
                return Err(RuntimeException::new(BString::from("Could not create a Composer\\Composer instance, you must inject one if this command is not used with a Composer\\Console\\Application instance"))
                .into());
            };
            let composer = {
                let mut app_ref = application.borrow_mut();
                let app_dyn: &mut dyn shirabe_symfony_console::application::Application =
                    &mut *app_ref;
                let app = app_dyn
                    .as_any_mut()
                    .downcast_mut::<Application>()
                    .expect("a Composer command's application is a shirabe Application");
                app.get_composer(true, disable_plugins, disable_scripts)?
            };
            *self.composer.borrow_mut() = composer;
        }

        Ok(self
            .composer
            .borrow()
            .clone()
            .expect("requireComposer always yields a Composer or errors"))
    }

    fn try_composer(
        &self,
        disable_plugins: Option<bool>,
        disable_scripts: Option<bool>,
    ) -> Option<PartialComposerHandle> {
        if self.composer.borrow().is_none()
            && let Some(application) = self.get_application()
        {
            let result = {
                let mut app_ref = application.borrow_mut();
                let app_dyn: &mut dyn shirabe_symfony_console::application::Application =
                    &mut *app_ref;
                let app = app_dyn
                    .as_any_mut()
                    .downcast_mut::<Application>()
                    .expect("a Composer command's application is a shirabe Application");
                app.get_composer(false, disable_plugins, disable_scripts)
            };
            if let Ok(composer) = result {
                *self.composer.borrow_mut() = composer;
            }
        }

        self.composer.borrow().clone()
    }

    fn set_composer(&self, composer: PartialComposerHandle) {
        *self.composer.borrow_mut() = Some(composer);
    }

    fn reset_composer(&self) -> anyhow::Result<()> {
        *self.composer.borrow_mut() = None;
        if let Some(application) = self.get_application() {
            let mut app_ref = application.borrow_mut();
            let app_dyn: &mut dyn shirabe_symfony_console::application::Application = &mut *app_ref;
            let app = app_dyn
                .as_any_mut()
                .downcast_mut::<Application>()
                .expect("a Composer command's application is a shirabe Application");
            app.reset_composer();
        }
        Ok(())
    }

    fn get_io(&self) -> std::rc::Rc<dyn IOInterface> {
        if self.io.borrow().is_none() {
            match self.get_application() {
                Some(application) => {
                    let io = {
                        let app_ref = application.borrow();
                        let app_dyn: &dyn shirabe_symfony_console::application::Application =
                            &*app_ref;
                        let app = app_dyn
                            .as_any()
                            .downcast_ref::<Application>()
                            .expect("a Composer command's application is a shirabe Application");
                        app.get_io()
                    };
                    *self.io.borrow_mut() = Some(io);
                }
                None => {
                    *self.io.borrow_mut() = Some(std::rc::Rc::new(NullIO::new()));
                }
            }
        }

        self.io.borrow().clone().unwrap()
    }

    fn set_io(&self, io: std::rc::Rc<dyn IOInterface>) {
        *self.io.borrow_mut() = Some(io);
    }

    fn create_composer_instance(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        io: std::rc::Rc<dyn IOInterface>,
        config: Option<IndexMap<BString, PhpMixed>>,
        disable_plugins: bool,
        disable_scripts: Option<bool>,
    ) -> anyhow::Result<PartialComposerHandle> {
        let disable_plugins = disable_plugins
            || input
                .borrow()
                .has_parameter_option(&["--no-plugins"], false);
        let disable_scripts = disable_scripts.unwrap_or(false)
            || input
                .borrow()
                .has_parameter_option(&["--no-scripts"], false);

        let (disable_plugins, disable_scripts) =
            apply_application_defaults(self.get_application(), disable_plugins, disable_scripts);

        let disable_plugins_kind = if disable_plugins {
            DisablePlugins::All
        } else {
            DisablePlugins::None
        };
        let config = config.map(LocalConfigInput::Data);
        Factory::create(io, config, disable_plugins_kind, disable_scripts).map(|c| c.upcast())
    }

    fn get_preferred_install_options(
        &self,
        config: &Config,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        keep_vcs_requires_prefer_source: bool,
    ) -> anyhow::Result<(bool, bool)> {
        let mut prefer_source = false;
        let mut prefer_dist = false;

        let preferred_install = config.get_preferred_install()?;
        if preferred_install.loosely_equals("source") {
            prefer_source = true;
        } else if preferred_install.loosely_equals("dist") {
            prefer_dist = true;
        }

        if !input.borrow().has_option("prefer-dist") || !input.borrow().has_option("prefer-source")
        {
            return Ok((prefer_source, prefer_dist));
        }

        if input.borrow().has_option("prefer-install")
            && input
                .borrow()
                .get_option("prefer-install")?
                .as_string()
                .is_some()
        {
            if input
                .borrow()
                .get_option("prefer-source")?
                .as_bool()
                .unwrap_or(false)
            {
                return Err(InvalidArgumentException::new(BString::from(
                    "--prefer-source can not be used together with --prefer-install",
                ))
                .into());
            }
            if input
                .borrow()
                .get_option("prefer-dist")?
                .as_bool()
                .unwrap_or(false)
            {
                return Err(InvalidArgumentException::new(BString::from(
                    "--prefer-dist can not be used together with --prefer-install",
                ))
                .into());
            }
            let prefer_install = input.borrow().get_option("prefer-install")?;
            let prefer_install_value: &[u8] = prefer_install.as_string().unwrap_or_default();
            match prefer_install_value {
                b"dist" => {
                    input
                        .borrow_mut()
                        .set_option("prefer-dist", InputValue::Bool(true))?;
                }
                b"source" => {
                    input
                        .borrow_mut()
                        .set_option("prefer-source", InputValue::Bool(true))?;
                }
                b"auto" => {
                    prefer_dist = false;
                    prefer_source = false;
                }
                other => {
                    return Err(UnexpectedValueException::new(bformat!(
                        "--prefer-install accepts one of \"dist\", \"source\" or \"auto\", got {}",
                        bstr::BStr::new(other)
                    ))
                    .into());
                }
            }
        }

        if input
            .borrow()
            .get_option("prefer-source")?
            .as_bool()
            .unwrap_or(false)
            || input
                .borrow()
                .get_option("prefer-dist")?
                .as_bool()
                .unwrap_or(false)
            || (keep_vcs_requires_prefer_source
                && input.borrow().has_option("keep-vcs")
                && input
                    .borrow()
                    .get_option("keep-vcs")?
                    .as_bool()
                    .unwrap_or(false))
        {
            prefer_source = input
                .borrow()
                .get_option("prefer-source")?
                .as_bool()
                .unwrap_or(false)
                || (keep_vcs_requires_prefer_source
                    && input.borrow().has_option("keep-vcs")
                    && input
                        .borrow()
                        .get_option("keep-vcs")?
                        .as_bool()
                        .unwrap_or(false));
            prefer_dist = input
                .borrow()
                .get_option("prefer-dist")?
                .as_bool()
                .unwrap_or(false);
        }

        Ok((prefer_source, prefer_dist))
    }

    fn get_platform_requirement_filter(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
    ) -> anyhow::Result<std::rc::Rc<dyn PlatformRequirementFilterInterface>> {
        if !input.borrow().has_option("ignore-platform-reqs")
            || !input.borrow().has_option("ignore-platform-req")
        {
            return Err(LogicException::new(BString::from("Calling getPlatformRequirementFilter from a command which does not define the --ignore-platform-req[s] flags is not permitted."))
            .into());
        }

        if input
            .borrow()
            .get_option("ignore-platform-reqs")?
            .as_bool()
            .unwrap_or(false)
        {
            return Ok(PlatformRequirementFilterFactory::ignore_all());
        }

        let ignores: PhpMixed = input.borrow().get_option("ignore-platform-req")?.into();
        if count(&ignores) > 0 {
            return PlatformRequirementFilterFactory::from_bool_or_list(ignores);
        }

        Ok(PlatformRequirementFilterFactory::ignore_nothing())
    }

    fn format_requirements(
        &self,
        requirements: Vec<BString>,
    ) -> anyhow::Result<IndexMap<BString, BString>> {
        let mut requires: IndexMap<BString, BString> = IndexMap::new();
        let requirements = self.normalize_requirements(requirements)?;
        for requirement in requirements {
            if !requirement.contains_key(B("version")) {
                return Err(UnexpectedValueException::new(bformat!(
                    "Option {} is missing a version constraint, use e.g. {}:^1.0",
                    requirement.get(B("name")).cloned().unwrap_or_default(),
                    requirement.get(B("name")).cloned().unwrap_or_default()
                ))
                .into());
            }
            requires.insert(
                requirement.get(B("name")).cloned().unwrap_or_default(),
                requirement.get(B("version")).cloned().unwrap_or_default(),
            );
        }

        Ok(requires)
    }

    fn normalize_requirements(
        &self,
        requirements: Vec<BString>,
    ) -> anyhow::Result<Vec<IndexMap<BString, BString>>> {
        let parser: VersionParser = VersionParser::new();

        parser.parse_name_version_pairs(requirements)
    }

    fn render_table(
        &self,
        table: Vec<Vec<BString>>,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
    ) -> anyhow::Result<()> {
        let mut renderer = Table::new(output);
        renderer
            .set_style("compact".into())
            .expect("Table::set_style I/O cannot fail")
            .expect("'compact' is a built-in table style");
        renderer
            .set_rows(
                table
                    .into_iter()
                    .map(|row| {
                        // Table writes to the output directly so ConsoleIO does not get to sanitize the cells
                        row.into_iter()
                            .map(|cell| Cell::from(ConsoleIO::sanitize(cell, true)))
                            .collect::<Vec<_>>()
                            .into()
                    })
                    .collect(),
            )
            .render()?;
        let _ = TableSeparator::new();

        Ok(())
    }

    fn get_terminal_width(&self) -> i64 {
        let terminal = Terminal::new();
        let mut width = terminal.get_width();

        if Platform::is_windows() {
            width -= 1;
        } else {
            width = width.max(80);
        }

        width
    }

    fn get_audit_format(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        opt_name: &BStr,
    ) -> anyhow::Result<BString> {
        if !input.borrow().has_option(opt_name) {
            return Err(LogicException::new(bformat!(
                "This should not be called on a Command which has no {opt_name} option defined."
            ))
            .into());
        }

        let val = input.borrow().get_option(opt_name)?;
        let formats: Vec<PhpMixed> = Auditor::FORMATS
            .iter()
            .map(|s| PhpMixed::string(*s))
            .collect();
        if !in_array_strict(val.clone(), &formats) {
            return Err(InvalidArgumentException::new(bformat!(
                "--{opt_name} must be one of {}.",
                implode(", ", &Auditor::FORMATS)
            ))
            .into());
        }

        Ok(val.as_string().unwrap_or_default().to_owned())
    }

    fn create_policy_config(
        &self,
        config: &Config,
        input: Option<std::rc::Rc<std::cell::RefCell<dyn InputInterface>>>,
    ) -> anyhow::Result<PolicyConfig> {
        let mut policy_config = PolicyConfig::from_config(config)?;

        // --no-blocking / --no-security-blocking: disable ALL blocking (advisories + malware + abandoned + cooldown + custom)
        let option_set = |name: &BStr| -> anyhow::Result<bool> {
            let Some(input) = &input else {
                return Ok(false);
            };
            let input = input.borrow();
            Ok(input.has_option(name) && input.get_option(name)?.to_bool())
        };
        let no_blocking = Platform::get_bool_env("COMPOSER_NO_BLOCKING", Some(false))?
            == Some(true)
            || Platform::get_bool_env("COMPOSER_NO_SECURITY_BLOCKING", Some(false))? == Some(true)
            || option_set(BStr::new("no-security-blocking"))?
            || option_set(BStr::new("no-blocking"))?;

        if no_blocking {
            policy_config = policy_config.with_blocking_disabled();
        } else if option_set(BStr::new("no-cooldown"))? {
            policy_config = policy_config.with_cooldown_blocking_disabled();
        }

        Ok(policy_config)
    }

    fn create_audit_config(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
    ) -> anyhow::Result<AuditConfig> {
        // Handle both --audit and --no-audit flags
        let audit = if input.borrow().has_option("audit") {
            input
                .borrow()
                .get_option("audit")?
                .as_bool()
                .unwrap_or(false)
        } else {
            !(input.borrow().has_option("no-audit")
                && input
                    .borrow()
                    .get_option("no-audit")?
                    .as_bool()
                    .unwrap_or(false))
        };
        let audit_format = if input.borrow().has_option("audit-format") {
            self.get_audit_format(input.clone(), BStr::new("audit-format"))?
        } else {
            Auditor::FORMAT_SUMMARY.to_owned()
        };

        Ok(AuditConfig::new(audit, audit_format))
    }
}

/// PHP: `$application instanceof Application && $application->getDisablePluginsByDefault()`
/// (same for `getDisableScriptsByDefault()`), ORed into the caller's flags.
fn apply_application_defaults(
    application: Option<
        std::rc::Rc<std::cell::RefCell<dyn shirabe_symfony_console::application::Application>>,
    >,
    mut disable_plugins: bool,
    mut disable_scripts: bool,
) -> (bool, bool) {
    if let Some(application) = application {
        let app_ref = application.borrow();
        let app_dyn: &dyn shirabe_symfony_console::application::Application = &*app_ref;
        let app = app_dyn
            .as_any()
            .downcast_ref::<Application>()
            .expect("a Composer command's application is a shirabe Application");
        disable_plugins = disable_plugins || app.get_disable_plugins_by_default();
        disable_scripts = disable_scripts || app.get_disable_scripts_by_default();
    }
    (disable_plugins, disable_scripts)
}

/// \Composer\Command\BaseCommand::complete — the suggested-values backport dispatch
/// (BaseCommand.php:198-215). Shared via a free function because Rust has no inheritance;
/// each command's `Command::complete` forwards here.
pub fn base_command_complete(
    cmd: &dyn BaseCommand,
    input: &shirabe_symfony_console::completion::CompletionInput,
    suggestions: &mut shirabe_symfony_console::completion::CompletionSuggestions,
) -> anyhow::Result<()> {
    use shirabe_symfony_console::completion::CompletionInput;

    // PHP: (string) $input->getCompletionName()
    let name = input.get_completion_name().unwrap_or_default();
    if CompletionInput::TYPE_OPTION_VALUE == input.get_completion_type()
        && cmd.get_definition().has_option(&name)
    {
        // PHP: ($option = $definition->getOption($name)) instanceof InputOption — the
        // Composer-typedness is tracked in the side map (see BaseCommandData).
        let option = cmd
            .base_command_data()
            .composer_options
            .borrow()
            .get(name.as_bstr())
            .cloned();
        if let Some(option) = option {
            return option.complete(cmd, input, suggestions);
        }
    } else if CompletionInput::TYPE_ARGUMENT_VALUE == input.get_completion_type()
        && cmd
            .get_definition()
            .has_argument(&ArgumentName::Name(name.clone()))
    {
        let argument = cmd
            .base_command_data()
            .composer_arguments
            .borrow()
            .get(name.as_bstr())
            .cloned();
        if let Some(argument) = argument {
            return argument.complete(cmd, input, suggestions);
        }
    }
    // PHP: parent::complete($input, $suggestions) — Symfony 5.4's Command::complete is a no-op.
    Ok(())
}

/// \Composer\Command\BaseCommand::initialize — runs for every Composer command after the
/// input is bound. Shared via a free function because Rust has no inheritance; each command's
/// `Command::initialize` forwards here so the leaf's `is_self_update_command()` override (and
/// future overrides) bind correctly.
pub fn base_command_initialize(
    cmd: &dyn BaseCommand,
    input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
    _output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
) -> anyhow::Result<()> {
    // initialize a plugin-enabled Composer instance, either local or global
    let disable_plugins = input
        .borrow()
        .has_parameter_option(&["--no-plugins"], false);
    let disable_scripts = input
        .borrow()
        .has_parameter_option(&["--no-scripts"], false);
    let (mut disable_plugins, mut disable_scripts) =
        apply_application_defaults(cmd.get_application(), disable_plugins, disable_scripts);

    if cmd.is_self_update_command() {
        disable_plugins = true;
        disable_scripts = true;
    }

    let composer = cmd.try_composer(Some(disable_plugins), Some(disable_scripts));
    let io = cmd.get_io();

    let disable_plugins_kind = if disable_plugins {
        DisablePlugins::All
    } else {
        DisablePlugins::None
    };
    let composer = if composer.is_none() {
        Factory::create_global(io.clone(), disable_plugins_kind, disable_scripts)?
    } else {
        composer
    };
    if let Some(composer) = composer.as_ref() {
        let command_name = cmd.get_name().unwrap_or_default();
        let pre_command_run_event = PreCommandRunEvent::new(
            PluginEvents::PRE_COMMAND_RUN.to_php_string(),
            input.clone(),
            command_name,
        );
        let pre_command_run_event_name = pre_command_run_event.get_name().to_owned();
        let dispatcher = composer.get_event_dispatcher();
        dispatcher.dispatch(
            Some(pre_command_run_event_name.as_ref()),
            Some(std::rc::Rc::new(pre_command_run_event)),
        )?;
    }

    if input.borrow().has_parameter_option(&["--no-ansi"], false)
        && input.borrow().has_option("no-progress")
    {
        input
            .borrow_mut()
            .set_option("no-progress", InputValue::Bool(true));
    }

    let env_options: IndexMap<&BStr, Vec<&BStr>> = [
        (BStr::new("COMPOSER_NO_AUDIT"), vec![BStr::new("no-audit")]),
        (
            BStr::new("COMPOSER_NO_DEV"),
            vec![BStr::new("no-dev"), BStr::new("update-no-dev")],
        ),
        (
            BStr::new("COMPOSER_PREFER_STABLE"),
            vec![BStr::new("prefer-stable")],
        ),
        (
            BStr::new("COMPOSER_PREFER_LOWEST"),
            vec![BStr::new("prefer-lowest")],
        ),
        (
            BStr::new("COMPOSER_MINIMAL_CHANGES"),
            vec![BStr::new("minimal-changes")],
        ),
        (
            BStr::new("COMPOSER_WITH_DEPENDENCIES"),
            vec![BStr::new("with-dependencies")],
        ),
        (
            BStr::new("COMPOSER_WITH_ALL_DEPENDENCIES"),
            vec![BStr::new("with-all-dependencies")],
        ),
        (
            BStr::new("COMPOSER_NO_SECURITY_BLOCKING"),
            vec![BStr::new("no-security-blocking")],
        ),
        (
            BStr::new("COMPOSER_NO_BLOCKING"),
            vec![BStr::new("no-blocking")],
        ),
    ]
    .into_iter()
    .collect();
    for (env_name, option_names) in &env_options {
        for option_name in option_names {
            if input.borrow().has_option(option_name)
                && !input
                    .borrow()
                    .get_option(option_name)?
                    .as_bool()
                    .unwrap_or(false)
                && boolval(&Platform::get_env(env_name))
            {
                input
                    .borrow_mut()
                    .set_option(option_name, InputValue::Bool(true));
            }
        }
    }

    if input.borrow().has_option("ignore-platform-reqs")
        && !input
            .borrow()
            .get_option("ignore-platform-reqs")?
            .as_bool()
            .unwrap_or(false)
        && boolval(&Platform::get_env("COMPOSER_IGNORE_PLATFORM_REQS"))
    {
        input
            .borrow_mut()
            .set_option("ignore-platform-reqs", InputValue::Bool(true));

        io.write_error("<warning>COMPOSER_IGNORE_PLATFORM_REQS is set. You may experience unexpected errors.</warning>");
    }

    if input.borrow().has_option("ignore-platform-req")
        && (!input.borrow().has_option("ignore-platform-reqs")
            || !input
                .borrow()
                .get_option("ignore-platform-reqs")?
                .as_bool()
                .unwrap_or(false))
    {
        let ignore_platform_req_env = Platform::get_env("COMPOSER_IGNORE_PLATFORM_REQ");
        let ignore_str = ignore_platform_req_env.clone().unwrap_or_default();
        if 0 == count(&PhpMixed::from(
            input.borrow().get_option("ignore-platform-req")?,
        )) && ignore_platform_req_env.is_some()
            && !ignore_str.is_empty()
        {
            input.borrow_mut().set_option(
                "ignore-platform-req",
                InputValue::Array(explode(",", &ignore_str)),
            );

            io.write_error(bformat!("<warning>COMPOSER_IGNORE_PLATFORM_REQ is set to ignore {ignore_str}. You may experience unexpected errors.</warning>"));
        }
    }

    Ok(())
}
