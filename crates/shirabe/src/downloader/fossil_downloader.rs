//! ref: composer/src/Composer/Downloader/FossilDownloader.php sha1:f6704c4c29df5de57bb48e78a83f1d6d1521a717

use crate::config::Config;
use crate::downloader::{
    ChangeReportInterface, DownloaderInterface, VcsCapableDownloaderInterface, VcsDownloader,
    VcsDownloaderBase,
};
use crate::io::{IOInterface, IOInterfaceWrite};
use crate::package::PackageInterfaceHandle;
use crate::util::{Filesystem, ProcessExecutor, Url};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    PhpMixed, RuntimeException, bformat, impl_php_class, implode, path_from_bytes, php_regex,
    preg_is_match, preg_split, realpath, trim,
};

#[derive(Debug)]
pub struct FossilDownloader {
    inner: VcsDownloaderBase,
}

impl_php_class!(FossilDownloader, r"Composer\Downloader\FossilDownloader");

impl FossilDownloader {
    pub fn new(
        io: std::rc::Rc<dyn IOInterface>,
        config: std::rc::Rc<Config>,
        process: std::rc::Rc<ProcessExecutor>,
        fs: std::rc::Rc<Filesystem>,
    ) -> Self {
        Self {
            inner: VcsDownloaderBase::new(io, config, Some(process), Some(fs)),
        }
    }

    fn execute(
        &self,
        command: Vec<BString>,
        cwd: Option<&std::path::Path>,
        output: &mut BString,
    ) -> anyhow::Result<()> {
        if self.inner.process.execute(&command, output, cwd)? != 0 {
            return Err(RuntimeException::new(Url::sanitize(bformat!(
                "Failed to execute {}\n\n{}",
                implode(" ", &command),
                self.inner.process.get_error_output()
            )))
            .into());
        }
        Ok(())
    }
}

impl VcsDownloader for FossilDownloader {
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
        self.assert_valid_reference(package.get_source_reference().as_ref().map(|r| r.as_bstr()))?;

        self.inner.config.prohibit_url_by_config(
            url,
            Some(self.inner.io.clone()),
            &indexmap::IndexMap::new(),
        )?;

        let repo_file = bformat!("{path}.fossil");
        let real_path: Option<std::path::PathBuf> = realpath(path);

        self.inner.io.write_error(bformat!(
            "Cloning {}",
            package.get_source_reference().unwrap_or_default()
        ));

        let mut output = BString::default();
        self.execute(
            vec![
                "fossil".into(),
                "clone".into(),
                "--".into(),
                url.into(),
                repo_file.clone(),
            ],
            None,
            &mut output,
        )?;
        self.execute(
            vec![
                "fossil".into(),
                "open".into(),
                "--nested".into(),
                "--".into(),
                repo_file,
            ],
            real_path.as_deref(),
            &mut output,
        )?;
        self.execute(
            vec![
                "fossil".into(),
                "update".into(),
                "--".into(),
                package.get_source_reference().unwrap_or_default(),
            ],
            real_path.as_deref(),
            &mut output,
        )?;

        Ok(None)
    }

    async fn do_update(
        &self,
        _initial: PackageInterfaceHandle,
        target: PackageInterfaceHandle,
        path: &std::path::Path,
        url: &bstr::BStr,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.assert_valid_reference(target.get_source_reference().as_ref().map(|r| r.as_bstr()))?;

        self.inner.config.prohibit_url_by_config(
            url,
            Some(self.inner.io.clone()),
            &indexmap::IndexMap::new(),
        )?;

        self.inner.io.write_error(bformat!(
            " Updating to {}",
            target.get_source_reference().unwrap_or_default()
        ));

        if !self.has_metadata_repository(path) {
            return Err(RuntimeException::new(bformat!("The .fslckout file is missing from {path}, see https://getcomposer.org/commit-deps for more information"))
            .into());
        }

        let real_path: Option<std::path::PathBuf> = realpath(path);
        let mut output = BString::default();
        self.execute(
            vec!["fossil".into(), "pull".into()],
            real_path.as_deref(),
            &mut output,
        )?;
        self.execute(
            vec![
                "fossil".into(),
                "up".into(),
                "--".into(),
                target.get_source_reference().unwrap_or_default(),
            ],
            real_path.as_deref(),
            &mut output,
        )?;

        Ok(None)
    }

    fn get_commit_logs(
        &self,
        from_reference: &bstr::BStr,
        to_reference: &bstr::BStr,
        path: &std::path::Path,
    ) -> anyhow::Result<bstr::BString> {
        self.assert_valid_reference(Some(from_reference))?;
        self.assert_valid_reference(Some(to_reference))?;

        let mut output = BString::default();
        self.execute(
            vec![
                "fossil".into(),
                "timeline".into(),
                "-t".into(),
                "ci".into(),
                "-W".into(),
                "0".into(),
                "-n".into(),
                "0".into(),
                "before".into(),
                to_reference.to_owned(),
            ],
            realpath(path).as_deref(),
            &mut output,
        )?;

        let mut log = BString::default();
        let match_pattern = bformat!("/\\d\\d:\\d\\d:\\d\\d\\s+\\[{to_reference}\\]/");

        let trimmed = trim(&output);
        let lines: Vec<BString> = if trimmed.is_empty() {
            vec![]
        } else {
            preg_split(php_regex!(r"{\r?\n}"), &trimmed)
        };

        for line in lines {
            if preg_is_match(&match_pattern, &line) {
                break;
            }
            log.extend_from_slice(&line);
        }

        Ok(log)
    }

    fn has_metadata_repository(&self, path: &std::path::Path) -> bool {
        path_from_bytes(&bformat!("{path}/.fslckout")).is_file()
            || path_from_bytes(&bformat!("{path}/_FOSSIL_")).is_file()
    }
}

#[async_trait::async_trait(?Send)]
impl ChangeReportInterface for FossilDownloader {
    async fn get_local_changes(
        &self,
        _package: PackageInterfaceHandle,
        path: &std::path::Path,
    ) -> anyhow::Result<Option<bstr::BString>> {
        if !self.has_metadata_repository(path) {
            return Ok(None);
        }

        let mut output = BString::default();
        self.inner.process.execute(
            &["fossil", "changes"],
            &mut output,
            realpath(path).as_deref(),
        )?;

        let output = trim(&output);

        Ok(if !output.is_empty() {
            Some(output)
        } else {
            None
        })
    }
}

impl VcsCapableDownloaderInterface for FossilDownloader {
    fn get_vcs_reference(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
    ) -> anyhow::Result<Option<bstr::BString>> {
        self.inner.get_vcs_reference(package, path)
    }
}

#[async_trait::async_trait(?Send)]
impl DownloaderInterface for FossilDownloader {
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
