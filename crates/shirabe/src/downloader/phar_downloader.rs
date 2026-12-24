//! ref: composer/src/Composer/Downloader/PharDownloader.php sha1:aceb50c4da81feda1321110a52fe2bba09d06d41

use crate::cache::Cache;
use crate::config::Config;
use crate::downloader::{
    ArchiveDownloader, ChangeReportInterface, DownloaderInterface, FileDownloader,
};
use crate::event_dispatcher::EventDispatcher;
use crate::io::IOInterface;
use crate::package::PackageInterfaceHandle;
use crate::util::{Filesystem, HttpDownloader, Platform, ProcessExecutor};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{Phar, PhpMixed, impl_php_class};

#[derive(Debug)]
pub struct PharDownloader {
    inner: FileDownloader,
    cleanup_executed: std::cell::RefCell<IndexMap<bstr::BString, bool>>,
}

impl_php_class!(PharDownloader, r"Composer\Downloader\PharDownloader");

impl PharDownloader {
    pub fn new(
        io: std::rc::Rc<dyn IOInterface>,
        config: std::rc::Rc<Config>,
        http_downloader: std::rc::Rc<HttpDownloader>,
        event_dispatcher: Option<std::rc::Rc<EventDispatcher>>,
        cache: Option<std::rc::Rc<std::cell::RefCell<Cache>>>,
        filesystem: std::rc::Rc<Filesystem>,
        process: std::rc::Rc<ProcessExecutor>,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            inner: FileDownloader::new(
                io,
                config,
                http_downloader,
                event_dispatcher,
                cache,
                Some(filesystem),
                Some(process),
            )?,
            cleanup_executed: std::cell::RefCell::new(IndexMap::new()),
        })
    }
}

impl ArchiveDownloader for PharDownloader {
    fn inner(&self) -> &FileDownloader {
        &self.inner
    }

    fn cleanup_executed(&self) -> &std::cell::RefCell<IndexMap<bstr::BString, bool>> {
        &self.cleanup_executed
    }

    async fn extract(
        &self,
        _package: PackageInterfaceHandle,
        file: &std::path::Path,
        path: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>> {
        // Guard against unsafe Phar/PharData metadata handling on PHP < 8.0
        Platform::assert_phar_metadata_safe()?;

        // Can throw an UnexpectedValueException
        let archive = Phar::new(file)?;
        archive.extract_to(path, None, true)?;
        // TODO: handle openssl signed phars
        // https://github.com/composer/composer/pull/33#issuecomment-2250768
        // https://github.com/koto/phar-util
        // http://blog.kotowicz.net/2010/08/hardening-php-how-to-securely-include.html

        Ok(None)
    }
}

#[async_trait::async_trait(?Send)]
impl ChangeReportInterface for PharDownloader {
    async fn get_local_changes(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
    ) -> anyhow::Result<Option<bstr::BString>> {
        self.inner.base_get_local_changes(self, package, path).await
    }
}

#[async_trait::async_trait(?Send)]
impl DownloaderInterface for PharDownloader {
    fn get_installation_source(&self) -> anyhow::Result<BString> {
        self.inner.get_installation_source()
    }

    fn as_change_report_interface(&self) -> Option<&dyn ChangeReportInterface> {
        Some(self)
    }

    async fn download_with_output(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
        output: bool,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.inner
            .download_with_output(package, path, prev_package, output)
            .await
    }

    async fn prepare(
        &self,
        r#type: &BStr,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        <Self as ArchiveDownloader>::prepare(self, r#type, package, path, prev_package).await
    }

    async fn install_with_output(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        output: bool,
    ) -> anyhow::Result<Option<PhpMixed>> {
        <Self as ArchiveDownloader>::install(self, package, path, output).await
    }

    async fn update(
        &self,
        initial: PackageInterfaceHandle,
        target: PackageInterfaceHandle,
        path: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>> {
        let appendix = self.get_install_operation_appendix(target.clone(), path);
        self.inner
            .base_update(self, appendix, initial, target, path)
            .await
    }

    async fn remove_with_output(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        output: bool,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.inner.remove_with_output(package, path, output).await
    }

    async fn cleanup(
        &self,
        r#type: &BStr,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        <Self as ArchiveDownloader>::cleanup(self, r#type, package, path, prev_package).await
    }
}
