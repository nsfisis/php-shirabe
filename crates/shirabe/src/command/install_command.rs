//! ref: composer/src/Composer/Command/InstallCommand.php sha1:a3151b7b36bc8457463dbb995e47ed1be8502bf8

use crate::advisory::Auditor;
use crate::command::{
    BaseCommand, BaseCommandData, CompletionTrait, base_command_complete, base_command_initialize,
};
use crate::composer::composer_full;
use crate::console::input::{InputArgument, InputOption, SuggestedValues};
use crate::delegate_base_command_trait_impls_to_inner;
use crate::installer::Installer;
use crate::io::IOInterfaceWrite;
use crate::plugin::{CommandEvent, PluginEvents};
use bstr::{BStr, BString};
use shirabe_php_shim::{InvalidArgumentException, bformat, impl_php_class, implode};
use shirabe_symfony_console::command::Command;
use shirabe_symfony_console::input::{InputInterface, InputInterfaceByName, InputValue};
use shirabe_symfony_console::output::OutputInterface;

#[derive(Debug)]
pub struct InstallCommand {
    base_command_data: BaseCommandData,
}

impl_php_class!(InstallCommand, r"Composer\Command\InstallCommand");

impl Default for InstallCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl InstallCommand {
    pub fn new() -> Self {
        let command = InstallCommand {
            base_command_data: BaseCommandData::new(None),
        };
        command
            .configure()
            .expect("InstallCommand::configure uses static, valid metadata");
        command
    }
}

#[async_trait::async_trait(?Send)]
impl Command for InstallCommand {
    fn configure(&self) -> anyhow::Result<()> {
        self.set_name("install".into())?;
        self.set_aliases(vec!["i".into()])?;
        self.set_description("Installs the project dependencies from the composer.lock file if present, or falls back on the composer.json".into());
        self.set_definition(&[
            InputOption::new("prefer-source", None, Some(InputOption::VALUE_NONE), "Forces installation from package sources when possible, including VCS information.", None).unwrap().into(),
            InputOption::new("prefer-dist", None, Some(InputOption::VALUE_NONE), "Forces installation from package dist (default behavior).", None).unwrap().into(),
            InputOption::with_suggested_values("prefer-install", None, Some(InputOption::VALUE_REQUIRED), "Forces installation from package dist|source|auto (auto chooses source for dev versions, dist for the rest).", None, self.suggest_prefer_install()).unwrap().into(),
            InputOption::new("dry-run", None, Some(InputOption::VALUE_NONE), "Outputs the operations but will not execute anything (implicitly enables --verbose).", None).unwrap().into(),
            InputOption::new("download-only", None, Some(InputOption::VALUE_NONE), "Download only, do not install packages.", None).unwrap().into(),
            InputOption::new("dev", None, Some(InputOption::VALUE_NONE), "DEPRECATED: Enables installation of require-dev packages (enabled by default, only present for BC).", None).unwrap().into(),
            InputOption::new("no-suggest", None, Some(InputOption::VALUE_NONE), "DEPRECATED: This flag does not exist anymore.", None).unwrap().into(),
            InputOption::new("no-dev", None, Some(InputOption::VALUE_NONE), "Disables installation of require-dev packages.", None).unwrap().into(),
            InputOption::new("no-security-blocking", None, Some(InputOption::VALUE_NONE), "DEPRECATED: use --no-blocking instead. Allows installing packages with security advisories, that are abandoned or that are still in the cooldown period (can also be set via the COMPOSER_NO_SECURITY_BLOCKING=1 env var).", None).unwrap().into(),
            InputOption::new("no-blocking", None, Some(InputOption::VALUE_NONE), "Disables all policy blocking during this command, including the cooldown period (can also be set via the COMPOSER_NO_BLOCKING=1 env var).", None).unwrap().into(),
            InputOption::new("no-autoloader", None, Some(InputOption::VALUE_NONE), "Skips autoloader generation", None).unwrap().into(),
            InputOption::new("no-progress", None, Some(InputOption::VALUE_NONE), "Do not output download progress.", None).unwrap().into(),
            InputOption::new("no-install", None, Some(InputOption::VALUE_NONE), "Do not use, only defined here to catch misuse of the install command.", None).unwrap().into(),
            InputOption::new("audit", None, Some(InputOption::VALUE_NONE), "Run an audit after installation is complete.", None).unwrap().into(),
            InputOption::with_suggested_values("audit-format", None, Some(InputOption::VALUE_REQUIRED), "Audit output format. Must be \"table\", \"plain\", \"json\", or \"summary\".", Some(InputValue::from(Auditor::FORMAT_SUMMARY)), SuggestedValues::List(Auditor::FORMATS.iter().map(|s| (*s).to_owned()).collect())).unwrap().into(),
            InputOption::new("verbose", Some("v|vv|vvv".into()), Some(InputOption::VALUE_NONE), "Shows more details including new commits pulled in when updating packages.", None).unwrap().into(),
            InputOption::new("optimize-autoloader", Some("o".into()), Some(InputOption::VALUE_NONE), "Optimize autoloader during autoloader dump", None).unwrap().into(),
            InputOption::new("classmap-authoritative", Some("a".into()), Some(InputOption::VALUE_NONE), "Autoload classes from the classmap only. Implicitly enables `--optimize-autoloader`.", None).unwrap().into(),
            InputOption::new("strict-psr-autoloader", None, Some(InputOption::VALUE_NONE), "Return a failed status code (6) if PSR-4 or PSR-0 mapping errors are present. Requires --optimize-autoloader to work.", None).unwrap().into(),
            InputOption::new("apcu-autoloader", None, Some(InputOption::VALUE_NONE), "Use APCu to cache found/not-found classes.", None).unwrap().into(),
            InputOption::new("apcu-autoloader-prefix", None, Some(InputOption::VALUE_REQUIRED), "Use a custom prefix for the APCu autoloader cache. Implicitly enables --apcu-autoloader", None).unwrap().into(),
            InputOption::new("ignore-platform-req", None, Some(InputOption::VALUE_REQUIRED | InputOption::VALUE_IS_ARRAY), "Ignore a specific platform requirement (php & ext- packages).", None).unwrap().into(),
            InputOption::new("ignore-platform-reqs", None, Some(InputOption::VALUE_NONE), "Ignore all platform requirements (php & ext- packages).", None).unwrap().into(),
            InputArgument::new("packages", Some(InputArgument::IS_ARRAY | InputArgument::OPTIONAL), "Should not be provided, use shirabe require instead to add a given package to composer.json.", None).unwrap().into(),
        ]);
        self.set_help(
            "The <info>install</info> command reads the composer.lock file from\n\
            the current directory, processes it, and downloads and installs all the\n\
            libraries and dependencies outlined in that file. If the file does not\n\
            exist it will look for composer.json and do the same.\n\n\
            <info>shirabe install</info>\n\n\
            Read more at https://getcomposer.org/doc/03-cli.md#install-i"
                .into(),
        );
        Ok(())
    }

    async fn execute(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
    ) -> anyhow::Result<i64> {
        let io = self.get_io().clone();

        if input.borrow().get_option("dev")?.as_bool().unwrap_or(false) {
            io.write_error("<warning>You are using the deprecated option \"--dev\". It has no effect and will break in Composer 3.</warning>");
        }
        if input
            .borrow()
            .get_option("no-suggest")?
            .as_bool()
            .unwrap_or(false)
        {
            io.write_error("<warning>You are using the deprecated option \"--no-suggest\". It has no effect and will break in Composer 3.</warning>");
        }

        let args = input.borrow().get_argument("packages")?;
        let args_vec: Vec<bstr::BString> = args
            .as_array()
            .map(<[bstr::BString]>::to_vec)
            .unwrap_or_default();
        if !args_vec.is_empty() {
            io.write_error(bformat!("<error>Invalid argument {}. Use \"shirabe require {}\" instead to add packages to your composer.json.</error>", implode(" ", &args_vec), implode(" ", &args_vec)));
            return Ok(1);
        }

        if input
            .borrow()
            .get_option("no-install")?
            .as_bool()
            .unwrap_or(false)
        {
            io.write_error("<error>Invalid option \"--no-install\". Use \"shirabe update --no-install\" instead if you are trying to update the composer.lock file.</error>");
            return Ok(1);
        }

        let composer_handle = self.require_composer(None, None)?;
        let composer = composer_full(&composer_handle);

        // Composer warns here that it runs slower without the curl extension when there is no lock
        // file. Shirabe does not use curl for its own downloads, so there is nothing to warn about.

        let command_event =
            CommandEvent::new(PluginEvents::COMMAND, "install", input.clone(), output);
        let command_event_name = command_event.get_name().to_owned();
        composer.get_event_dispatcher().dispatch(
            Some(command_event_name.as_ref()),
            Some(std::rc::Rc::new(command_event)),
        )?;

        let mut install = Installer::create(io.clone(), &composer_handle);

        let config = composer.get_config();
        let (prefer_source, prefer_dist) =
            self.get_preferred_install_options(&config, input.clone(), false)?;

        let optimize = input
            .borrow()
            .get_option("optimize-autoloader")?
            .as_bool()
            .unwrap_or(false)
            || config.get_truthy("optimize-autoloader")?;
        let authoritative = input
            .borrow()
            .get_option("classmap-authoritative")?
            .as_bool()
            .unwrap_or(false)
            || config.get_truthy("classmap-authoritative")?;
        let apcu_prefix = input
            .borrow()
            .get_option("apcu-autoloader-prefix")?
            .as_string()
            .map(BStr::to_owned);
        let apcu = apcu_prefix.is_some()
            || input
                .borrow()
                .get_option("apcu-autoloader")?
                .as_bool()
                .unwrap_or(false)
            || config.get_truthy("apcu-autoloader")?;

        if input
            .borrow()
            .get_option("strict-psr-autoloader")?
            .as_bool()
            .unwrap_or(false)
            && !optimize
            && !authoritative
        {
            return Err(InvalidArgumentException::new(BString::from(
                "--strict-psr-autoloader mode only works with optimized autoloader, use --optimize-autoloader or --classmap-authoritative if you want a strict return value.",
            ))
            .into());
        }

        composer.get_installation_manager().set_output_progress(
            !input
                .borrow()
                .get_option("no-progress")?
                .as_bool()
                .unwrap_or(false),
        );

        install
            .set_dry_run(
                input
                    .borrow()
                    .get_option("dry-run")?
                    .as_bool()
                    .unwrap_or(false),
            )
            .set_download_only(
                input
                    .borrow()
                    .get_option("download-only")?
                    .as_bool()
                    .unwrap_or(false),
            )
            .set_verbose(
                input
                    .borrow()
                    .get_option("verbose")?
                    .as_bool()
                    .unwrap_or(false),
            )
            .set_prefer_source(prefer_source)
            .set_prefer_dist(prefer_dist)
            .set_dev_mode(
                !input
                    .borrow()
                    .get_option("no-dev")?
                    .as_bool()
                    .unwrap_or(false),
            )
            .set_dump_autoloader(
                !input
                    .borrow()
                    .get_option("no-autoloader")?
                    .as_bool()
                    .unwrap_or(false),
            )
            .set_optimize_autoloader(optimize)
            .set_class_map_authoritative(authoritative)
            .set_strict_psr_autoloader(
                input
                    .borrow()
                    .get_option("strict-psr-autoloader")?
                    .as_bool()
                    .unwrap_or(false),
            )
            .set_apcu_autoloader(apcu, apcu_prefix)
            .set_platform_requirement_filter(self.get_platform_requirement_filter(input.clone())?)
            .set_policy_config(
                self.create_policy_config(&composer.get_config(), Some(input.clone()))?,
            )
            .set_audit_config(self.create_audit_config(input.clone())?)
            .set_error_on_audit(
                input
                    .borrow()
                    .get_option("audit")?
                    .as_bool()
                    .unwrap_or(false),
            );

        if input
            .borrow()
            .get_option("no-plugins")?
            .as_bool()
            .unwrap_or(false)
        {
            install.disable_plugins();
        }

        install.run().await
    }

    fn initialize(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
    ) -> anyhow::Result<()> {
        base_command_initialize(self, input, output)
    }

    fn complete(
        &self,
        input: &shirabe_symfony_console::completion::CompletionInput,
        suggestions: &mut shirabe_symfony_console::completion::CompletionSuggestions,
    ) -> anyhow::Result<()> {
        base_command_complete(self, input, suggestions)
    }

    shirabe_symfony_console::delegate_command_trait_impls_to_inner!(base_command_data);
}

impl BaseCommand for InstallCommand {
    fn base_command_data(&self) -> &BaseCommandData {
        &self.base_command_data
    }

    delegate_base_command_trait_impls_to_inner!(base_command_data);
}
