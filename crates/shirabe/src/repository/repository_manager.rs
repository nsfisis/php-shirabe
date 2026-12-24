//! ref: composer/src/Composer/Repository/RepositoryManager.php sha1:ff778903a188bd60ff356235b56ab42c3b1c48a8

use crate::config::Config;
use crate::event_dispatcher::EventDispatcher;
use crate::io::{IOInterface, IOInterfaceWrite};
use crate::package::PackageInterfaceHandle;
use crate::repository::{
    ArtifactRepository, ComposerRepository, ConfigurableRepositoryInterface as _, FilterRepository,
    FindPackageConstraint, PackageRepository, PathRepository, RepositoryInterfaceHandle,
    VcsRepository,
};
use crate::util::{HttpDownloader, ProcessExecutor};
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_binding_macros::php_binding;
use shirabe_php_shim::{
    InvalidArgumentException, PhpMixed, PhpProp, RuntimeException, ToPhpString, bformat,
    json_encode,
};
use shirabe_semver::constraint::AnyConstraint;

#[derive(Debug)]
pub struct RepositoryManager {
    local_repository: PhpProp<Option<RepositoryInterfaceHandle>>,
    repositories: PhpProp<std::rc::Rc<Vec<RepositoryInterfaceHandle>>>,
    repository_classes: PhpProp<std::rc::Rc<IndexMap<BString, BString>>>,
    io: std::rc::Rc<dyn IOInterface>,
    config: std::rc::Rc<Config>,
    http_downloader: std::rc::Rc<HttpDownloader>,
    event_dispatcher: Option<std::rc::Rc<EventDispatcher>>,
    process: std::rc::Rc<ProcessExecutor>,
    /// empty if none of them have http headers configured
    header_repositories: PhpProp<Option<std::rc::Rc<Vec<RepositoryInterfaceHandle>>>>,
}

impl RepositoryManager {
    pub fn new(
        io: std::rc::Rc<dyn IOInterface>,
        config: std::rc::Rc<Config>,
        http_downloader: std::rc::Rc<HttpDownloader>,
        event_dispatcher: Option<std::rc::Rc<EventDispatcher>>,
        process: Option<std::rc::Rc<ProcessExecutor>>,
    ) -> Self {
        let process =
            process.unwrap_or_else(|| std::rc::Rc::new(ProcessExecutor::new(Some(io.clone()))));
        Self {
            local_repository: PhpProp::new(None),
            repositories: PhpProp::default(),
            repository_classes: PhpProp::default(),
            io,
            config,
            http_downloader,
            event_dispatcher,
            process,
            header_repositories: PhpProp::new(None),
        }
    }

    pub fn find_package(
        &self,
        name: &BStr,
        constraint: &AnyConstraint,
    ) -> anyhow::Result<Option<PackageInterfaceHandle>> {
        for repository in self.repositories.cloned().iter() {
            if let Some(package) = repository
                .find_package(name, FindPackageConstraint::Constraint(constraint.clone()))?
            {
                return Ok(Some(package));
            }
        }
        Ok(None)
    }

    pub fn find_packages(
        &self,
        name: &BStr,
        constraint: &AnyConstraint,
    ) -> anyhow::Result<Vec<PackageInterfaceHandle>> {
        let mut packages: Vec<PackageInterfaceHandle> = vec![];
        for repository in self.get_repositories() {
            for p in repository.find_packages(
                name,
                Some(FindPackageConstraint::Constraint(constraint.clone())),
            )? {
                packages.push(p);
            }
        }
        Ok(packages)
    }

    pub fn add_repository(&self, repository: RepositoryInterfaceHandle) {
        self.repositories
            .update(|repositories| std::rc::Rc::make_mut(repositories).push(repository));
        self.header_repositories.set(None);
    }

    pub fn prepend_repository(&self, repository: RepositoryInterfaceHandle) {
        self.repositories
            .update(|repositories| std::rc::Rc::make_mut(repositories).insert(0, repository));
        self.header_repositories.set(None);
    }

    pub fn create_repository(
        &self,
        r#type: &BStr,
        config: IndexMap<BString, PhpMixed>,
        name: Option<&BStr>,
    ) -> anyhow::Result<RepositoryInterfaceHandle> {
        let repository_classes = self.repository_classes.cloned();
        if !repository_classes.contains_key(r#type) {
            return Err(InvalidArgumentException::new(bformat!(
                "Repository type is not registered: {}",
                r#type
            ))
            .into());
        }

        if config.get(B("packagist")).and_then(|v| v.as_bool()) == Some(false) {
            let config_json = json_encode(&PhpMixed::Array(
                config.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            ))
            .unwrap_or_default();
            self.io.write_error(bformat!("<warning>Repository \"{}\" ({config_json}) has a packagist key which should be in its own repository definition</warning>", name.unwrap_or_default()));
        }

        let class = repository_classes[r#type].clone();

        let has_filter = config.contains_key(B("only"))
            || config.contains_key(B("exclude"))
            || config.contains_key(B("canonical"));
        let filter_config = if has_filter {
            Some(config.clone())
        } else {
            None
        };

        let mut cleaned_config = config;
        cleaned_config.shift_remove(B("only"));
        cleaned_config.shift_remove(B("exclude"));
        cleaned_config.shift_remove(B("canonical"));

        // PHP instantiates `new $class(...)` dynamically; the port matches on the known
        // repository class names instead.
        let repository = self.create_repository_by_class(class.as_bstr(), cleaned_config)?;

        if let Some(filter_config) = filter_config {
            return Ok(RepositoryInterfaceHandle::new(FilterRepository::new(
                repository,
                filter_config,
            )?));
        }

        Ok(repository)
    }

    fn create_repository_by_class(
        &self,
        class: &BStr,
        config: IndexMap<BString, PhpMixed>,
    ) -> anyhow::Result<RepositoryInterfaceHandle> {
        // PHP: `new $class($config, $this->io, $this->config, $this->httpDownloader,
        // $this->eventDispatcher, $this->process)`. Rust cannot instantiate by string class name, so
        // dispatch over the classes registered in `createDefaultRepositoryManager`.
        match class.as_bytes() {
            b"Composer\\Repository\\ComposerRepository" => {
                Ok(RepositoryInterfaceHandle::new(ComposerRepository::new(
                    config,
                    self.io.clone(),
                    &self.config,
                    self.http_downloader.clone(),
                    self.event_dispatcher.clone(),
                )?))
            }
            b"Composer\\Repository\\PackageRepository" => Ok(RepositoryInterfaceHandle::new(
                PackageRepository::new(config),
            )),
            b"Composer\\Repository\\VcsRepository" => {
                Ok(RepositoryInterfaceHandle::new(VcsRepository::new(
                    config,
                    self.io.clone(),
                    self.config.clone(),
                    self.http_downloader.clone(),
                    self.event_dispatcher.clone(),
                    Some(self.process.clone()),
                    None,
                    None,
                )?))
            }
            b"Composer\\Repository\\ArtifactRepository" => Ok(RepositoryInterfaceHandle::new(
                ArtifactRepository::new(config, self.io.clone())?,
            )),
            b"Composer\\Repository\\PathRepository" => {
                Ok(RepositoryInterfaceHandle::new(PathRepository::new(
                    config,
                    self.io.clone(),
                    self.config.clone(),
                    Some(self.http_downloader.clone()),
                    self.event_dispatcher.clone(),
                    Some(self.process.clone()),
                )?))
            }
            // TODO(plugin): `setRepositoryClass` lets a plugin register a repository class of
            // its own, which needs a Rust-side counterpart before it can be built here.
            _ => Err(RuntimeException::new(bformat!(
                "Repository class has no Rust implementation: {class}"
            ))
            .into()),
        }
    }

    pub fn set_repository_class(&self, r#type: &BStr, class: &BStr) {
        self.repository_classes.update(|repository_classes| {
            std::rc::Rc::make_mut(repository_classes)
                .insert(bstr::BString::from(r#type), class.to_php_string())
        });
    }

    pub fn get_repositories(&self) -> Vec<RepositoryInterfaceHandle> {
        std::rc::Rc::unwrap_or_clone(self.repositories.cloned())
    }

    /// For testing only: exposes the private `repository_classes` map so tests
    /// can assert on its registered type keys (PHP reads it via ReflectionProperty).
    pub fn __repository_classes(&self) -> IndexMap<BString, BString> {
        std::rc::Rc::unwrap_or_clone(self.repository_classes.cloned())
    }

    pub fn set_local_repository(&self, repository: RepositoryInterfaceHandle) {
        self.local_repository.set(Some(repository));
    }

    pub fn get_local_repository(&self) -> RepositoryInterfaceHandle {
        self.local_repository.cloned().unwrap()
    }

    /// Restores the http headers configured on the composer repository the package's dist URL belongs to
    ///
    /// Headers often contain credentials so they are not stored in composer.lock and installed.json, see remove_restorable_http_headers()
    pub fn restore_http_headers(&self, package: PackageInterfaceHandle) -> anyhow::Result<()> {
        let mut options = (*package.get_transport_options()).clone();
        if package.as_alias().is_some() || Self::get_http_header(&options).is_some() {
            return Ok(());
        }

        if let Some(headers) = self.find_http_headers(&package)? {
            let http = options
                .entry("http".into())
                .or_insert_with(|| PhpMixed::Array(IndexMap::new()));
            if !matches!(http, PhpMixed::Array(_)) {
                *http = PhpMixed::Array(IndexMap::new());
            }
            if let PhpMixed::Array(http) = http {
                http.insert("header".into(), headers);
            }
            package.set_transport_options(options);
        }

        Ok(())
    }

    /// Removes the http headers from a dumped package if restore_http_headers() can restore them
    pub fn remove_restorable_http_headers(
        &self,
        package: PackageInterfaceHandle,
        mut data: IndexMap<BString, PhpMixed>,
    ) -> anyhow::Result<IndexMap<BString, PhpMixed>> {
        let Some(PhpMixed::Array(transport_options)) = data.get_mut(B("transport-options")) else {
            return Ok(data);
        };
        let Some(header) = Self::get_http_header(transport_options) else {
            return Ok(data);
        };
        if self.find_http_headers(&package)?.as_ref() != Some(header) {
            return Ok(data);
        }

        if let Some(PhpMixed::Array(http)) = transport_options.get_mut(B("http")) {
            http.shift_remove(B("header"));
            if http.is_empty() {
                transport_options.shift_remove(B("http"));
            }
        }
        if transport_options.is_empty() {
            data.shift_remove(B("transport-options"));
        }

        Ok(data)
    }

    /// Returns the http headers of the most specific composer repository the package's dist URL belongs to
    fn find_http_headers(
        &self,
        package: &PackageInterfaceHandle,
    ) -> anyhow::Result<Option<PhpMixed>> {
        let header_repositories = match self.header_repositories.cloned() {
            Some(header_repositories) => header_repositories,
            None => {
                let mut header_repositories = vec![];
                let mut has_headers = false;
                for repo in self.repositories.cloned().iter() {
                    let repo = match repo.as_any().downcast_ref::<FilterRepository>() {
                        Some(filter_repository) => filter_repository.get_repository(),
                        None => repo.clone(),
                    };
                    if let Some(composer_repository) =
                        repo.as_any().downcast_ref::<ComposerRepository>()
                    {
                        has_headers = has_headers
                            || Self::get_repo_http_header(composer_repository)?.is_some();
                        header_repositories.push(repo);
                    }
                }
                if !has_headers {
                    header_repositories.clear();
                }
                let header_repositories = std::rc::Rc::new(header_repositories);
                self.header_repositories
                    .set(Some(header_repositories.clone()));
                header_repositories
            }
        };

        let mut r#match: Option<&ComposerRepository> = None;
        for repo in header_repositories.iter() {
            let repo = repo
                .as_any()
                .downcast_ref::<ComposerRepository>()
                .expect("only composer repositories are collected");
            if r#match
                .is_none_or(|r#match| repo.get_base_url().len() > r#match.get_base_url().len())
                && repo.is_own_dist_url(package)
            {
                r#match = Some(repo);
            }
        }

        match r#match {
            Some(repo) => Self::get_repo_http_header(repo),
            None => Ok(None),
        }
    }

    /// PHP: `$repo->getRepoConfig()['options']['http']['header'] ?? null`
    fn get_repo_http_header(repo: &ComposerRepository) -> anyhow::Result<Option<PhpMixed>> {
        Ok(repo
            .get_repo_config()?
            .get(B("options"))
            .and_then(|options| options.as_array())
            .and_then(Self::get_http_header)
            .cloned())
    }

    /// PHP: `$options['http']['header'] ?? null`
    fn get_http_header(options: &IndexMap<BString, PhpMixed>) -> Option<&PhpMixed> {
        options
            .get(B("http"))
            .and_then(|http| http.as_array())
            .and_then(|http| http.get(B("header")))
            .filter(|header| !matches!(header, PhpMixed::Null))
    }

    pub fn get_http_downloader(&self) -> std::rc::Rc<HttpDownloader> {
        self.http_downloader.clone()
    }
}

// Composer's PartialComposer::setRepositoryManager() accepts any RepositoryManager subclass, so
// plugins may swap in a replacement. The interface captures the methods reached through Composer's
// accessor.
#[php_binding(r"Composer\Repository\RepositoryManager")]
pub trait RepositoryManagerInterface: std::fmt::Debug {
    fn get_local_repository(&self) -> RepositoryInterfaceHandle;
    fn get_repositories(&self) -> Vec<RepositoryInterfaceHandle>;
    fn create_repository(
        &self,
        r#type: &BStr,
        config: IndexMap<BString, PhpMixed>,
        name: Option<&BStr>,
    ) -> anyhow::Result<RepositoryInterfaceHandle>;
    fn add_repository(&self, repository: RepositoryInterfaceHandle);
    fn set_local_repository(&self, repository: RepositoryInterfaceHandle);
    fn restore_http_headers(&self, package: PackageInterfaceHandle) -> anyhow::Result<()>;
    fn remove_restorable_http_headers(
        &self,
        package: PackageInterfaceHandle,
        data: IndexMap<BString, PhpMixed>,
    ) -> anyhow::Result<IndexMap<BString, PhpMixed>>;
    fn get_http_downloader(&self) -> std::rc::Rc<HttpDownloader>;
}

impl RepositoryManagerInterface for RepositoryManager {
    fn get_local_repository(&self) -> RepositoryInterfaceHandle {
        self.get_local_repository()
    }

    fn get_repositories(&self) -> Vec<RepositoryInterfaceHandle> {
        self.get_repositories()
    }

    fn create_repository(
        &self,
        r#type: &BStr,
        config: IndexMap<BString, PhpMixed>,
        name: Option<&BStr>,
    ) -> anyhow::Result<RepositoryInterfaceHandle> {
        self.create_repository(r#type, config, name)
    }

    fn add_repository(&self, repository: RepositoryInterfaceHandle) {
        self.add_repository(repository);
    }

    fn set_local_repository(&self, repository: RepositoryInterfaceHandle) {
        self.set_local_repository(repository);
    }

    fn restore_http_headers(&self, package: PackageInterfaceHandle) -> anyhow::Result<()> {
        self.restore_http_headers(package)
    }

    fn remove_restorable_http_headers(
        &self,
        package: PackageInterfaceHandle,
        data: IndexMap<BString, PhpMixed>,
    ) -> anyhow::Result<IndexMap<BString, PhpMixed>> {
        self.remove_restorable_http_headers(package, data)
    }

    fn get_http_downloader(&self) -> std::rc::Rc<HttpDownloader> {
        self.get_http_downloader()
    }
}
