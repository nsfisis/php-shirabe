//! ref: composer/src/Composer/Command/SuggestsCommand.php sha1:0467b754e2880599cf5ff730b2690a2cc37cf8a1

use crate::command::{
    BaseCommand, BaseCommandData, CompletionTrait, base_command_complete, base_command_initialize,
};
use crate::composer::composer_full;
use crate::console::input::{InputArgument, InputOption};
use crate::delegate_base_command_trait_impls_to_inner;
use crate::installer::SuggestedPackagesReporter;
use crate::io::IOInterfaceWrite as _;
use crate::package::{BasePackageHandle, PackageInterfaceHandle, RootPackageInterfaceHandle};
use crate::repository::{
    InstalledRepository, PlatformRepository, RepositoryInterface, RepositoryInterfaceHandle,
    RootPackageRepository,
};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{PhpMixed, bformat, impl_php_class, implode, strtolower};
use shirabe_symfony_console::command::Command;
use shirabe_symfony_console::input::{InputInterface, InputInterfaceByName};
use shirabe_symfony_console::output::OutputInterface;

#[derive(Debug)]
pub struct SuggestsCommand {
    base_command_data: BaseCommandData,
}

impl_php_class!(SuggestsCommand, r"Composer\Command\SuggestsCommand");

impl Default for SuggestsCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl SuggestsCommand {
    pub fn new() -> Self {
        let command = SuggestsCommand {
            base_command_data: BaseCommandData::new(None),
        };
        command
            .configure()
            .expect("SuggestsCommand::configure uses static, valid metadata");
        command
    }
}

#[async_trait::async_trait(?Send)]
impl Command for SuggestsCommand {
    fn configure(&self) -> anyhow::Result<()> {
        self.set_name("suggests".into())?;
        self.set_description("Shows package suggestions".into());
        self.set_definition(&[
            InputOption::new(
                "by-package",
                None,
                Some(InputOption::VALUE_NONE),
                "Groups output by suggesting package (default)",
                None,
            )
            .unwrap()
            .into(),
            InputOption::new(
                "by-suggestion",
                None,
                Some(InputOption::VALUE_NONE),
                "Groups output by suggested package",
                None,
            )
            .unwrap()
            .into(),
            InputOption::new(
                "all",
                Some("a".into()),
                Some(InputOption::VALUE_NONE),
                "Show suggestions from all dependencies, including transitive ones",
                None,
            )
            .unwrap()
            .into(),
            InputOption::new(
                "list",
                None,
                Some(InputOption::VALUE_NONE),
                "Show only list of suggested package names",
                None,
            )
            .unwrap()
            .into(),
            InputOption::new(
                "no-dev",
                None,
                Some(InputOption::VALUE_NONE),
                "Exclude suggestions from require-dev packages",
                None,
            )
            .unwrap()
            .into(),
            InputArgument::with_suggested_values(
                "packages",
                Some(InputArgument::IS_ARRAY | InputArgument::OPTIONAL),
                "Packages that you want to list suggestions from.",
                None,
                self.suggest_installed_package(true, false),
            )
            .unwrap()
            .into(),
        ]);
        self.set_help(
            "\nThe <info>%command.name%</info> command shows a sorted list of suggested packages.\n\nRead more at https://getcomposer.org/doc/03-cli.md#suggests".into(),
        );
        Ok(())
    }

    async fn execute(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        _output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
    ) -> anyhow::Result<i64> {
        let composer = self.require_composer(None, None)?;
        let composer = composer_full(&composer);

        let mut installed_repos: Vec<RepositoryInterfaceHandle> =
            vec![RepositoryInterfaceHandle::new(RootPackageRepository::new(
                RootPackageInterfaceHandle::dup(&composer.get_package()),
            ))];

        if composer.get_locker().is_locked() {
            let platform_overrides = composer.get_locker().get_platform_overrides()?;
            let platform_overrides: IndexMap<BString, PhpMixed> = platform_overrides
                .into_iter()
                .map(|(k, v)| (k, PhpMixed::string(v)))
                .collect();
            installed_repos.push(RepositoryInterfaceHandle::new(PlatformRepository::new(
                vec![],
                platform_overrides,
                None,
                None,
            )?));
            let locked_repo = composer.get_locker().get_locked_repository(
                !input
                    .borrow()
                    .get_option("no-dev")?
                    .as_bool()
                    .unwrap_or(false),
            )?;
            installed_repos.push(locked_repo.into());
        } else {
            let platform_overrides = composer.get_config().get_map("platform")?;
            installed_repos.push(RepositoryInterfaceHandle::new(PlatformRepository::new(
                vec![],
                platform_overrides,
                None,
                None,
            )?));
            installed_repos.push(composer.get_repository_manager().get_local_repository());
        }

        let installed_repo = InstalledRepository::new(installed_repos);
        let filter: Vec<BString> = input
            .borrow()
            .get_argument("packages")?
            .as_array()
            .unwrap_or_default()
            .to_vec();
        let normalized_filter: Vec<BString> = filter.iter().map(strtolower).collect();
        let no_dev = input
            .borrow()
            .get_option("no-dev")?
            .as_bool()
            .unwrap_or(false);
        let validation_repo = if composer.get_locker().is_locked() && no_dev {
            Some(InstalledRepository::new(vec![
                composer.get_locker().get_locked_repository(true)?.into(),
            ]))
        } else {
            None
        };
        let validation_repo = validation_repo.as_ref().unwrap_or(&installed_repo);

        let mut missing_packages: Vec<&BString> = vec![];
        let mut excluded_packages: Vec<&BString> = vec![];
        for (index, package) in normalized_filter.iter().enumerate() {
            let package = BStr::new(package);
            if !RepositoryInterface::find_packages(&installed_repo, package, None)?.is_empty() {
                continue;
            }

            if !RepositoryInterface::find_packages(validation_repo, package, None)?.is_empty() {
                excluded_packages.push(&filter[index]);
            } else {
                missing_packages.push(&filter[index]);
            }
        }

        let mut errors: Vec<BString> = vec![];
        match missing_packages.as_slice() {
            [] => {}
            [package] => errors.push(bformat!("Package \"{package}\" is not installed.")),
            packages => errors.push(bformat!(
                "Packages \"{}\" are not installed.",
                implode("\", \"", packages)
            )),
        }
        match excluded_packages.as_slice() {
            [] => {}
            [package] => errors.push(bformat!("Package \"{package}\" is excluded by --no-dev.")),
            packages => errors.push(bformat!(
                "Packages \"{}\" are excluded by --no-dev.",
                implode("\", \"", packages)
            )),
        }
        if !errors.is_empty() {
            for error in errors {
                self.get_io()
                    .write_error(bformat!("<error>{error}</error>"));
            }

            return Ok(1);
        }

        let mut reporter = SuggestedPackagesReporter::new(self.get_io().clone());
        let mut packages = RepositoryInterface::get_packages(&installed_repo)?;
        let root_pkg_as_base: BasePackageHandle = composer.get_package().clone().into();
        packages.push(root_pkg_as_base);
        for package in &packages {
            if !normalized_filter.is_empty() && !normalized_filter.contains(&package.get_name()) {
                continue;
            }
            reporter.add_suggestions_from_package(package.clone());
        }

        let mut mode = SuggestedPackagesReporter::MODE_BY_PACKAGE;

        if input
            .borrow()
            .get_option("by-suggestion")?
            .as_bool()
            .unwrap_or(false)
        {
            mode = SuggestedPackagesReporter::MODE_BY_SUGGESTION;
        }
        if input
            .borrow()
            .get_option("by-package")?
            .as_bool()
            .unwrap_or(false)
        {
            mode |= SuggestedPackagesReporter::MODE_BY_PACKAGE;
        }
        if input
            .borrow()
            .get_option("list")?
            .as_bool()
            .unwrap_or(false)
        {
            mode = SuggestedPackagesReporter::MODE_LIST;
        }

        let only_dependents_of: Option<PackageInterfaceHandle> = if normalized_filter.is_empty()
            && !input.borrow().get_option("all")?.as_bool().unwrap_or(false)
        {
            Some(composer.get_package().clone().into())
        } else {
            None
        };

        reporter.output(mode, Some(&installed_repo), only_dependents_of)?;

        Ok(0)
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

impl BaseCommand for SuggestsCommand {
    fn base_command_data(&self) -> &BaseCommandData {
        &self.base_command_data
    }

    delegate_base_command_trait_impls_to_inner!(base_command_data);
}
