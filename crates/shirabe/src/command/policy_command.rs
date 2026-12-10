//! ref: composer/src/Composer/Command/PolicyCommand.php sha1:7a491b614e37d32638511a2e389a17c5eaba506f

use crate::command::{BaseCommand, BaseCommandData, BaseConfigCommand, base_command_complete};
use crate::config::{Config, ConfigSourceInterface, JsonConfigSource};
use crate::console::input::{InputArgument, InputOption, SuggestedValues};
use crate::delegate_base_command_trait_impls_to_inner;
use crate::factory::Factory;
use crate::filter_list::source::SourceValidator;
use crate::io::IOInterfaceWrite;
use crate::json::JsonFile;
use crate::policy::PolicyConfig;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    InvalidArgumentException, PhpMixed, RuntimeException, ToPhpString, bformat, impl_php_class,
    is_array, php_regex, preg_is_match, strpos, strtolower,
};
use shirabe_symfony_console::command::Command;
use shirabe_symfony_console::input::{InputInterface, InputInterfaceByName};
use shirabe_symfony_console::output::OutputInterface;

/// Manage dependency policies and their sources.
///
/// Examples:
///  - composer policy add-source my-policy url https://example.org/my-pkgs.json
///  - composer policy add-source my-policy '{"type":"url","url":"https://example.org/my-pkgs.json"}'
#[derive(Debug)]
pub struct PolicyCommand {
    base_command_data: BaseCommandData,

    config: std::cell::RefCell<Option<std::rc::Rc<Config>>>,
    config_file: std::cell::RefCell<Option<std::rc::Rc<JsonFile>>>,
    config_source: std::cell::RefCell<Option<JsonConfigSource>>,
}

impl_php_class!(PolicyCommand, r"Composer\Command\PolicyCommand");

impl Default for PolicyCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl PolicyCommand {
    pub fn new() -> Self {
        let command = PolicyCommand {
            base_command_data: BaseCommandData::new(None),
            config: std::cell::RefCell::new(None),
            config_file: std::cell::RefCell::new(None),
            config_source: std::cell::RefCell::new(None),
        };
        command
            .configure()
            .expect("PolicyCommand::configure uses static, valid metadata");
        command
    }

    fn assert_custom_list_name(&self, name: &BStr) -> anyhow::Result<()> {
        if PolicyConfig::BUILTIN_LIST_NAMES.contains(&name) {
            return Err(RuntimeException::new(bformat!(
                "Built-in dependency policy \"{name}\" does not support sources. Use `shirabe config policy.{name}.<field>` to configure it."
            ))
            .into());
        }

        if let Some(error) = PolicyConfig::get_future_reserved_list_name_error(name) {
            return Err(RuntimeException::new(error).into());
        }

        if name.is_empty() || strpos(name, ".").is_some() {
            return Err(RuntimeException::new(bformat!(
                "Invalid dependency policy name \"{name}\"."
            ))
            .into());
        }

        Ok(())
    }

    fn validate_source_config(&self, list_name: &BStr, source: &PhpMixed) -> anyhow::Result<()> {
        let source_validator = SourceValidator::new();
        source_validator.validate(list_name, source)?;

        Ok(())
    }

    fn suggest_list_names(&self) -> SuggestedValues {
        SuggestedValues::Closure(Box::new(|this, input, _suggestions| {
            let action = input.get_argument("action")?;
            if action.as_string() != Some(BStr::new("add-source")) {
                return Ok(vec![]);
            }

            let this = this
                .as_any()
                .downcast_ref::<PolicyCommand>()
                .expect("suggestListNames is bound to PolicyCommand");
            // PHP passes the CompletionInput itself; the accessors only read from it, so a
            // clone behind a fresh handle is equivalent.
            let input_handle: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> =
                std::rc::Rc::new(std::cell::RefCell::new(input.clone()));
            let config = Factory::create_config(None, None)?;
            let config_file = JsonFile::new(
                this.get_composer_config_file(input_handle, &config)?,
                None,
                None,
            )?;
            if !config_file.exists() {
                return Ok(vec![]);
            }

            let data = config_file.read()?;
            let policy = data
                .get("config")
                .and_then(|config| config.get("policy"))
                .cloned()
                .unwrap_or(PhpMixed::List(vec![]));
            let entries: Vec<BString> = match &policy {
                PhpMixed::Array(map) => map.keys().cloned().collect(),
                PhpMixed::List(list) => (0..list.len()).map(|i| bformat!("{i}")).collect(),
                _ => return Ok(vec![]),
            };

            let mut names: Vec<BString> = vec![];
            for list_name in entries {
                if PolicyConfig::BUILTIN_LIST_NAMES.contains(&list_name.as_bstr())
                    || PolicyConfig::NON_LIST_KEYS.contains(&list_name.as_bstr())
                {
                    continue;
                }
                names.push(list_name);
            }
            names.sort();

            Ok(names)
        }))
    }

    fn suggest_arg1(&self) -> SuggestedValues {
        SuggestedValues::Closure(Box::new(|_this, input, _suggestions| {
            if input.get_argument("action")?.as_string() == Some(BStr::new("add-source")) {
                return Ok(vec!["url".into()]);
            }

            Ok(vec![])
        }))
    }
}

#[async_trait::async_trait(?Send)]
impl Command for PolicyCommand {
    fn configure(&self) -> anyhow::Result<()> {
        self.set_name("policy".into())?;
        self.set_description("Manages custom dependency policies and their sources".into());
        self.set_definition(&[
            InputOption::new(
                "global",
                Some("g".into()),
                Some(InputOption::VALUE_NONE),
                "Apply command to the global config file",
                None,
            )
            .unwrap()
            .into(),
            InputOption::new(
                "file",
                Some("f".into()),
                Some(InputOption::VALUE_REQUIRED),
                "If you want to choose a different composer.json or config.json",
                None,
            )
            .unwrap()
            .into(),
            InputArgument::with_suggested_values(
                "action",
                Some(InputArgument::REQUIRED),
                "Action to perform: add-source",
                None,
                SuggestedValues::List(vec![BString::from("add-source")]),
            )
            .unwrap()
            .into(),
            InputArgument::with_suggested_values(
                "name",
                Some(InputArgument::OPTIONAL),
                "Policy name",
                None,
                self.suggest_list_names(),
            )
            .unwrap()
            .into(),
            InputArgument::with_suggested_values(
                "arg1",
                Some(InputArgument::OPTIONAL),
                "Source type (e.g. \"url\") for add-source",
                None,
                self.suggest_arg1(),
            )
            .unwrap()
            .into(),
            InputArgument::new(
                "arg2",
                Some(InputArgument::OPTIONAL),
                "URL for add-source (if not using JSON)",
                None,
            )
            .unwrap()
            .into(),
        ]);
        self.set_help(
            "This command lets you manage custom dependency policies and their sources in composer.json.\n\n\
            Examples:\n  \
            shirabe policy add-source my-policy url https://example.org/my-pkgs.json\n  \
            shirabe policy add-source my-policy '{\"type\":\"url\",\"url\":\"https://example.org/my-pkgs.json\"}'\n\n\
            Adding a source for a dependency policy that does not exist will create the policy.\n\n\
            Built-in dependency policies (advisories, malware, abandoned) do not accept sources and\n\
            are rejected by add-source. Use `shirabe config policy.<policy>.<field>`\n\
            to adjust their settings.\n\n\
            Use --global/-g to alter the global config.json instead.\n\
            Use --file to alter a specific file."
                .into(),
        );
        Ok(())
    }

    async fn execute(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        _output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
    ) -> anyhow::Result<i64> {
        let action = strtolower(input.borrow().get_argument("action")?.to_php_string());
        let list_name = input
            .borrow()
            .get_argument("name")?
            .as_string()
            .map(BString::from);
        let arg1 = input
            .borrow()
            .get_argument("arg1")?
            .as_string()
            .map(BString::from);
        let arg2 = input
            .borrow()
            .get_argument("arg2")?
            .as_string()
            .map(BString::from);

        match action.as_slice() {
            b"add-source" => {
                let Some(list_name) = list_name else {
                    return Err(RuntimeException::new(
                        "You must pass a dependency policy name. Example: shirabe policy add-source my-policy url https://example.org",
                    )
                    .into());
                };
                self.assert_custom_list_name(list_name.as_bstr())?;
                let Some(arg1) = arg1 else {
                    return Err(RuntimeException::new(
                        "You must pass the source type and a url, or a JSON string.",
                    )
                    .into());
                };

                let source_config = if preg_is_match(php_regex!(r"{^\s*\{}"), &arg1) {
                    let source_config = JsonFile::parse_json(Some(&arg1), None)?;
                    if !is_array(&source_config) {
                        return Err(RuntimeException::new("Source JSON must be an object.").into());
                    }
                    source_config
                } else {
                    let Some(arg2) = arg2 else {
                        return Err(RuntimeException::new(
                            "You must pass the source type and a url. Example: shirabe policy add-source my-policy url https://example.org",
                        )
                        .into());
                    };
                    let mut m = IndexMap::new();
                    m.insert("type".into(), PhpMixed::string(arg1));
                    m.insert("url".into(), PhpMixed::string(arg2));
                    PhpMixed::Array(m)
                };

                self.validate_source_config(list_name.as_bstr(), &source_config)?;

                let config_file = self.config_file.borrow().as_ref().unwrap().clone();
                let data = config_file.read()?;
                let mut current_sources: Vec<PhpMixed> = match data
                    .get("config")
                    .and_then(|config| config.get("policy"))
                    .and_then(|policy| policy.get(&list_name))
                    .and_then(|list| list.get("sources"))
                {
                    Some(PhpMixed::List(list)) => list.clone(),
                    Some(PhpMixed::Array(map)) => map.values().cloned().collect(),
                    _ => vec![],
                };

                let null = PhpMixed::Null;
                let source_type = source_config.get("type").unwrap_or(&null);
                let source_url = source_config.get("url").unwrap_or(&null);
                for existing in &current_sources {
                    if is_array(existing)
                        && existing.get("type").unwrap_or(&null) == source_type
                        && existing.get("url").unwrap_or(&null) == source_url
                    {
                        self.get_io().write(bformat!(
                            "<info>Source {} already present in policy {list_name}</info>",
                            source_url.to_php_string()
                        ));

                        return Ok(0);
                    }
                }

                current_sources.push(source_config);
                self.config_source
                    .borrow_mut()
                    .as_mut()
                    .unwrap()
                    .add_config_setting(
                        bformat!("policy.{list_name}.sources").as_bstr(),
                        PhpMixed::List(current_sources),
                    )?;

                Ok(0)
            }

            _ => Err(InvalidArgumentException::new(bformat!(
                "Unknown action \"{action}\". Use add-source."
            ))
            .into()),
        }
    }

    fn initialize(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
    ) -> anyhow::Result<()> {
        <Self as BaseConfigCommand>::initialize(self, input, output)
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

impl BaseCommand for PolicyCommand {
    fn base_command_data(&self) -> &BaseCommandData {
        &self.base_command_data
    }

    delegate_base_command_trait_impls_to_inner!(base_command_data);
}

impl BaseConfigCommand for PolicyCommand {
    fn config(&self) -> Option<std::rc::Rc<Config>> {
        self.config.borrow().clone()
    }

    fn set_config(&self, config: Option<std::rc::Rc<Config>>) {
        *self.config.borrow_mut() = config;
    }

    fn config_file(&self) -> Option<std::rc::Rc<JsonFile>> {
        self.config_file.borrow().clone()
    }

    fn set_config_file(&self, file: Option<std::rc::Rc<JsonFile>>) {
        *self.config_file.borrow_mut() = file;
    }

    fn set_config_source(&self, source: Option<JsonConfigSource>) {
        *self.config_source.borrow_mut() = source;
    }
}
