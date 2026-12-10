//! ref: composer/src/Composer/Command/AuditCommand.php sha1:fe01a587bdb611ad5bfffec5b7683132ad3b75fd

use crate::advisory::Auditor;
use crate::command::{
    BaseCommand, BaseCommandData, base_command_complete, base_command_initialize,
};
use crate::composer::{PartialComposerHandle, composer_full};
use crate::console::input::{InputOption, SuggestedValues};
use crate::delegate_base_command_trait_impls_to_inner;
use crate::filter_list::filter_list_provider::FilterListProviderSet;
use crate::io::IOInterfaceWrite;
use crate::package::PackageInterfaceHandle;
use crate::policy::list_policy_config;
use crate::repository::{InstalledRepository, RepositoryInterface, RepositorySet, RepositoryUtils};
use bstr::{BStr, BString};
use shirabe_php_shim::{
    InvalidArgumentException, PhpMixed, ToPhpString, UnexpectedValueException, bformat,
    impl_php_class, implode, in_array_strict,
};
use shirabe_symfony_console::command::Command;
use shirabe_symfony_console::input::{InputInterface, InputInterfaceByName, InputValue};
use shirabe_symfony_console::output::OutputInterface;

#[derive(Debug)]
pub struct AuditCommand {
    base_command_data: BaseCommandData,
}

impl_php_class!(AuditCommand, r"Composer\Command\AuditCommand");

impl Default for AuditCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl AuditCommand {
    pub fn new() -> Self {
        let command = AuditCommand {
            base_command_data: BaseCommandData::new(None),
        };
        command
            .configure()
            .expect("AuditCommand::configure uses static, valid metadata");
        command
    }

    fn get_packages(
        &self,
        composer: &PartialComposerHandle,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
    ) -> anyhow::Result<Vec<PackageInterfaceHandle>> {
        let composer = composer_full(composer);
        if input
            .borrow()
            .get_option("locked")?
            .as_bool()
            .unwrap_or(false)
        {
            let locker = composer.get_locker().clone();
            if !locker.is_locked() {
                return Err(UnexpectedValueException::new(BString::from("Valid composer.json and composer.lock files are required to run this command with --locked")).into());
            }
            let locked_repo = locker.get_locked_repository(
                !input
                    .borrow()
                    .get_option("no-dev")?
                    .as_bool()
                    .unwrap_or(false),
            )?;
            return locked_repo.get_packages();
        }

        let root_pkg = composer.get_package();
        let local_repo = composer.get_repository_manager().get_local_repository();
        let installed_repo = InstalledRepository::new(vec![local_repo]);

        if input
            .borrow()
            .get_option("no-dev")?
            .as_bool()
            .unwrap_or(false)
        {
            return Ok(RepositoryUtils::filter_required_packages(
                &installed_repo.get_packages()?,
                root_pkg.clone().into(),
                false,
                vec![],
            ));
        }

        installed_repo.get_packages()
    }
}

#[async_trait::async_trait(?Send)]
impl Command for AuditCommand {
    fn configure(&self) -> anyhow::Result<()> {
        self.set_name("audit".into())?;
        self.set_description(
            "Checks for security vulnerability advisories for installed packages".into(),
        );
        self.set_definition(&[
            InputOption::new(
                "no-dev",
                None,
                Some(InputOption::VALUE_NONE),
                "Disables auditing of require-dev packages.",
                None,
            )
            .unwrap()
            .into(),
            InputOption::with_suggested_values(
                "format",
                Some("f".into()),
                Some(InputOption::VALUE_REQUIRED),
                "Output format. Must be \"table\", \"plain\", \"json\", or \"summary\".",
                Some(InputValue::from(Auditor::FORMAT_TABLE)),
                SuggestedValues::List(Auditor::FORMATS.iter().map(|s| (*s).to_owned()).collect()),
            )
            .unwrap()
            .into(),
            InputOption::new(
                "locked",
                None,
                Some(InputOption::VALUE_NONE),
                "Audit based on the lock file instead of the installed packages.",
                None,
            )
            .unwrap()
            .into(),
            InputOption::with_suggested_values(
                "abandoned",
                None,
                Some(InputOption::VALUE_REQUIRED),
                "Behavior on abandoned packages. Must be \"ignore\", \"report\", or \"fail\".",
                None,
                SuggestedValues::List(
                    list_policy_config::AUDITS
                        .iter()
                        .map(|s| BString::from(*s))
                        .collect(),
                ),
            )
            .unwrap()
            .into(),
            InputOption::with_suggested_values(
                "ignore-severity",
                None,
                Some(InputOption::VALUE_IS_ARRAY | InputOption::VALUE_REQUIRED),
                "Ignore advisories of a certain severity level.",
                Some(InputValue::Array(vec![])),
                SuggestedValues::List(vec![
                    BString::from("low"),
                    BString::from("medium"),
                    BString::from("high"),
                    BString::from("critical"),
                ]),
            )
            .unwrap()
            .into(),
            InputOption::new(
                "ignore-unreachable",
                None,
                Some(InputOption::VALUE_NONE),
                "Ignore repositories that are unreachable or return a non-200 status code.",
                None,
            )
            .unwrap()
            .into(),
        ]);
        self.set_help(
            "The <info>audit</info> command checks for security vulnerability advisories for installed packages.\n\n\
            If you do not want to include dev dependencies in the audit you can omit them with --no-dev\n\n\
            If you want to ignore repositories that are unreachable or return a non-200 status code, use --ignore-unreachable\n\n\
            Read more at https://getcomposer.org/doc/03-cli.md#audit".into()
        );
        Ok(())
    }

    async fn execute(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        _output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
    ) -> anyhow::Result<i64> {
        let composer = self.require_composer(None, None)?;
        let packages = self.get_packages(&composer, input.clone())?;

        if packages.is_empty() {
            let root_package = composer.get_package();
            if !root_package.get_requires().is_empty()
                || (!input
                    .borrow()
                    .get_option("no-dev")?
                    .as_bool()
                    .unwrap_or(false)
                    && !root_package.get_dev_requires().is_empty())
            {
                self.get_io().write_error("No installed packages found. Please run \"composer install\" before running \"audit\" or pass \"--locked\" to audit the lock file.");

                return Ok(Auditor::STATUS_FAILED);
            }

            self.get_io().write_error("No packages - skipping audit.");

            return Ok(Auditor::STATUS_OK);
        }

        let composer = composer_full(&composer);
        let auditor = Auditor;
        let mut repo_set = RepositorySet::new(
            "stable",
            indexmap::IndexMap::new(),
            Vec::new(),
            indexmap::IndexMap::new(),
            indexmap::IndexMap::new(),
            indexmap::IndexMap::new(),
        );
        for repo in composer.get_repository_manager().get_repositories() {
            repo_set.add_repository(repo.clone())?;
        }

        let abandoned = input
            .borrow()
            .get_option("abandoned")?
            .as_string()
            .map(BString::from);
        if abandoned.is_some()
            && !in_array_strict(
                abandoned.clone().unwrap(),
                &list_policy_config::AUDITS
                    .iter()
                    .map(|s| PhpMixed::string(s.to_php_string()))
                    .collect::<Vec<_>>(),
            )
        {
            return Err(InvalidArgumentException::new(bformat!(
                "--abandoned must be one of {}.",
                implode(
                    ", ",
                    &list_policy_config::AUDITS
                        .iter()
                        .map(|s| s.to_php_string())
                        .collect::<Vec<_>>()
                )
            ))
            .into());
        }

        let mut policy_config =
            self.create_policy_config(&composer.get_config(), Some(input.clone()))?;
        if abandoned.is_some() {
            policy_config = policy_config.with_audit(abandoned);
        }

        let ignore_severities = input.borrow().get_option("ignore-severity")?;
        let ignore_severities = ignore_severities.as_array().unwrap_or_default();
        if !ignore_severities.is_empty() {
            policy_config = policy_config.with_ignore_severity(ignore_severities);
        }
        if input
            .borrow()
            .get_option("ignore-unreachable")?
            .as_bool()
            .unwrap_or(false)
        {
            policy_config = policy_config.with_ignore_unreachable(&[BStr::new("audit")])?;
        }

        let filter_list_provider_set = if policy_config.enabled {
            Some(FilterListProviderSet::create(
                &policy_config,
                composer.get_repository_manager().get_repositories(),
                composer.get_loop().get_http_downloader().clone(),
            )?)
        } else {
            None
        };

        let audit_format = self.get_audit_format(input, BStr::new("format"))?;
        Ok(auditor
            .audit(
                &self.get_io(),
                &repo_set,
                &policy_config,
                packages,
                BStr::new(&audit_format),
                false,
                filter_list_provider_set.as_ref(),
            )?
            .min(255))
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

impl BaseCommand for AuditCommand {
    fn base_command_data(&self) -> &BaseCommandData {
        &self.base_command_data
    }

    delegate_base_command_trait_impls_to_inner!(base_command_data);
}
