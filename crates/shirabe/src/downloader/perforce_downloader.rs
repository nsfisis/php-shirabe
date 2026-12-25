//! ref: composer/src/Composer/Downloader/PerforceDownloader.php sha1:f6cac0546ff9cca8abf41370dc998854482f70f2

use crate::config::Config;
use crate::downloader::{
    ChangeReportInterface, DownloaderInterface, VcsCapableDownloaderInterface, VcsDownloader,
    VcsDownloaderBase,
};
use crate::io::{IOInterface, IOInterfaceWrite};
use crate::package::PackageInterfaceHandle;
use crate::repository::VcsRepository;
use crate::util::{Filesystem, Perforce, PerforceInterface, ProcessExecutor};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{PhpMixed, bformat, impl_php_class, strpos, substr};

#[derive(Debug)]
pub struct PerforceDownloader {
    inner: VcsDownloaderBase,
    perforce: std::cell::RefCell<Option<Box<dyn PerforceInterface>>>,
}

impl_php_class!(
    PerforceDownloader,
    r"Composer\Downloader\PerforceDownloader"
);

impl PerforceDownloader {
    pub fn new(
        io: std::rc::Rc<dyn IOInterface>,
        config: std::rc::Rc<Config>,
        process: std::rc::Rc<ProcessExecutor>,
        fs: std::rc::Rc<Filesystem>,
    ) -> Self {
        Self {
            inner: VcsDownloaderBase::new(io, config, Some(process), Some(fs)),
            perforce: std::cell::RefCell::new(None),
        }
    }

    fn get_label_from_source_reference(&self, r#ref: &BStr) -> Option<BString> {
        let pos = strpos(r#ref, "@");
        if let Some(pos) = pos {
            return Some(substr(r#ref, pos as i64 + 1, None));
        }

        None
    }

    pub fn init_perforce(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        url: BString,
    ) -> anyhow::Result<()> {
        if let Some(perforce) = self.perforce.borrow_mut().as_mut() {
            perforce.initialize_path(path);
            return Ok(());
        }

        let repository = package.get_repository();
        let repo_config: Option<IndexMap<BString, PhpMixed>> = if let Some(repo) = repository {
            repo.as_any()
                .downcast_ref::<VcsRepository>()
                .map(|vcs_repo| self.get_repo_config(vcs_repo))
        } else {
            None
        };
        *self.perforce.borrow_mut() = Some(Box::new(Perforce::create(
            repo_config.unwrap_or_default(),
            url,
            path.to_path_buf(),
            self.inner.process.clone(),
            self.inner.io.clone(),
        )?));

        Ok(())
    }

    fn get_repo_config(&self, repository: &VcsRepository) -> IndexMap<BString, PhpMixed> {
        repository.get_repo_config().clone()
    }

    pub fn set_perforce(&self, perforce: Box<dyn PerforceInterface>) {
        *self.perforce.borrow_mut() = Some(perforce);
    }
}

impl VcsDownloader for PerforceDownloader {
    fn io(&self) -> std::rc::Rc<dyn IOInterface> {
        self.inner.io.clone()
    }

    fn config(&self) -> &std::rc::Rc<Config> {
        &self.inner.config
    }

    fn process(&self) -> &std::rc::Rc<ProcessExecutor> {
        &self.inner.process
    }

    fn filesystem(&self) -> &std::rc::Rc<Filesystem> {
        &self.inner.filesystem
    }

    fn has_cleaned_changes(&self) -> &std::cell::RefCell<IndexMap<bstr::BString, bool>> {
        &self.inner.has_cleaned_changes
    }

    async fn do_download(
        &self,
        _package: PackageInterfaceHandle,
        _path: &std::path::Path,
        _url: &bstr::BStr,
        _prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        Ok(None)
    }

    async fn do_install(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        url: &bstr::BStr,
    ) -> anyhow::Result<Option<PhpMixed>> {
        let source_ref = package.get_source_reference();
        self.assert_valid_reference(source_ref.as_ref().map(|r| r.as_bstr()))?;
        let label =
            self.get_label_from_source_reference(source_ref.clone().unwrap_or_default().as_bstr());

        self.inner.io.write_error(bformat!(
            "Cloning {}",
            source_ref.clone().unwrap_or_default()
        ));
        self.init_perforce(package, path, url.to_owned())?;
        {
            let mut perforce = self.perforce.borrow_mut();
            let perforce = perforce.as_mut().unwrap();
            perforce.set_stream(source_ref.unwrap_or_default().as_bstr());
            perforce.p4_login()?;
            perforce.write_p4_client_spec()?;
            perforce.connect_client()?;
            let result = perforce.sync_code_base(label);
            perforce.cleanup_client_spec();
            result?;
        }

        Ok(None)
    }

    async fn do_update(
        &self,
        _initial: PackageInterfaceHandle,
        target: PackageInterfaceHandle,
        path: &std::path::Path,
        url: &bstr::BStr,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.do_install(target, path, url).await
    }

    fn get_commit_logs(
        &self,
        from_reference: &bstr::BStr,
        to_reference: &bstr::BStr,
        _path: &std::path::Path,
    ) -> anyhow::Result<bstr::BString> {
        self.assert_valid_reference(Some(from_reference))?;
        self.assert_valid_reference(Some(to_reference))?;

        Ok(self
            .perforce
            .borrow_mut()
            .as_mut()
            .unwrap()
            .get_commit_logs(from_reference, to_reference)
            .unwrap_or_default())
    }

    fn has_metadata_repository(&self, _path: &std::path::Path) -> bool {
        true
    }
}

#[async_trait::async_trait(?Send)]
impl ChangeReportInterface for PerforceDownloader {
    async fn get_local_changes(
        &self,
        _package: PackageInterfaceHandle,
        _path: &std::path::Path,
    ) -> anyhow::Result<Option<bstr::BString>> {
        self.inner
            .io
            .write_error("Perforce driver does not check for local changes before overriding");

        Ok(None)
    }
}

impl VcsCapableDownloaderInterface for PerforceDownloader {
    fn get_vcs_reference(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
    ) -> anyhow::Result<Option<bstr::BString>> {
        self.inner.get_vcs_reference(package, path)
    }
}

#[async_trait::async_trait(?Send)]
impl DownloaderInterface for PerforceDownloader {
    fn as_change_report_interface(&self) -> Option<&dyn ChangeReportInterface> {
        Some(self)
    }

    fn as_vcs_capable_downloader_interface(&self) -> Option<&dyn VcsCapableDownloaderInterface> {
        Some(self)
    }

    fn get_installation_source(&self) -> anyhow::Result<BString> {
        Ok(<Self as VcsDownloader>::get_installation_source(self))
    }

    async fn download_with_output(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
        _output: bool,
    ) -> anyhow::Result<Option<PhpMixed>> {
        <Self as VcsDownloader>::download(self, package, path, prev_package).await
    }

    async fn prepare(
        &self,
        r#type: &BStr,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        <Self as VcsDownloader>::prepare(self, r#type, package, path, prev_package).await
    }

    async fn install_with_output(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        _output: bool,
    ) -> anyhow::Result<Option<PhpMixed>> {
        <Self as VcsDownloader>::install(self, package, path).await
    }

    async fn update(
        &self,
        initial: PackageInterfaceHandle,
        target: PackageInterfaceHandle,
        path: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>> {
        <Self as VcsDownloader>::update(self, initial, target, path).await
    }

    async fn remove_with_output(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        _output: bool,
    ) -> anyhow::Result<Option<PhpMixed>> {
        <Self as VcsDownloader>::remove(self, package, path).await
    }

    async fn cleanup(
        &self,
        r#type: &BStr,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        <Self as VcsDownloader>::cleanup(self, r#type, package, path, prev_package).await
    }
}
