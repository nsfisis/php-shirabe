//! ref: composer/src/Composer/DependencyResolver/LockTransaction.php sha1:27a7553094be78805fad0132e411529924294419

use crate::dependency_resolver::operation::AnyOperation;
use crate::dependency_resolver::{Decisions, Pool, Transaction};
use crate::exception::SecurityException;
use crate::package::{Package, PackageInterfaceHandle};
use crate::repository::ComposerRepository;
use crate::util::Filesystem;
use bstr::{B, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    ToPhpString as _, bformat, php_regex, preg_is_match, stripos, strtolower, trim,
};

#[derive(Debug)]
pub struct LockTransaction {
    inner: Transaction,
    /// packages in current lock file, platform repo or otherwise present
    /// Indexed by spl_object_id
    present_map: IndexMap<i64, PackageInterfaceHandle>,
    /// Packages which cannot be mapped, platform repo, root package, other fixed repos
    /// Indexed by package id
    unlockable_map: IndexMap<i64, PackageInterfaceHandle>,
    result_packages: IndexMap<BString, Vec<PackageInterfaceHandle>>,
}

impl LockTransaction {
    pub fn new(
        pool: &Pool,
        present_map: IndexMap<i64, PackageInterfaceHandle>,
        unlockable_map: IndexMap<i64, PackageInterfaceHandle>,
        decisions: &Decisions,
    ) -> anyhow::Result<Self> {
        let mut this = Self {
            inner: Transaction::default(),
            present_map,
            unlockable_map,
            result_packages: IndexMap::new(),
        };
        this.set_result_packages(pool, decisions)?;
        let all: Vec<PackageInterfaceHandle> = this
            .result_packages
            .get(b"all".as_slice())
            .map(|v| v.to_vec())
            .unwrap_or_default();
        for package in &all {
            Self::validate_local_paths(package)?;
        }
        let present: Vec<PackageInterfaceHandle> = this.present_map.values().cloned().collect();
        this.inner = Transaction::new(present, all)?;
        Ok(this)
    }

    /// Local paths are only meant for packages from local repositories, and once in the lock file
    /// the package's origin is lost, so remote ones are refused before they are locked.
    pub fn validate_local_paths(package: &PackageInterfaceHandle) -> anyhow::Result<()> {
        if package.as_alias().is_some() {
            return Ok(());
        }
        let Some(repo) = package.get_repository() else {
            return Ok(());
        };
        let Some(repo) = repo.as_any().downcast_ref::<ComposerRepository>() else {
            return Ok(());
        };
        if !preg_is_match(
            php_regex!("{^https?://}i"),
            repo.get_repo_config_pub()[B("url")].to_php_string(),
        ) {
            return Ok(());
        }

        if strtolower(trim(package.get_dist_type().unwrap_or_default())) == "path" {
            return Err(SecurityException::new(bformat!(
                "{} from {} has a path dist, which is only allowed in local repositories.",
                package.get_pretty_name(),
                repo.get_repo_name()
            ))
            .into());
        }

        let mut urls: IndexMap<BString, Option<BString>> = IndexMap::new();
        urls.insert("source.url".into(), package.get_source_url());
        urls.insert("dist.url".into(), package.get_dist_url());
        for (field, mirrors) in [
            ("source mirror", package.get_source_mirrors()),
            ("dist mirror", package.get_dist_mirrors()),
        ] {
            for mirror in mirrors.iter().flat_map(|mirrors| mirrors.iter()) {
                urls.insert(field.into(), Some(mirror.url.clone()));
            }
        }
        for (field, url) in urls {
            if let Some(url) = url
                && (stripos(trim(&url), "file:") == Some(0)
                    || Filesystem::is_local_path(trim(&url)))
            {
                return Err(SecurityException::new(bformat!(
                    "{} from {} has a {field} pointing to a local path, which is only allowed in local repositories: {url}",
                    package.get_pretty_name(),
                    repo.get_repo_name()
                ))
                .into());
            }
        }

        Ok(())
    }

    pub fn set_result_packages(
        &mut self,
        pool: &Pool,
        decisions: &Decisions,
    ) -> anyhow::Result<()> {
        let mut result_packages: IndexMap<BString, Vec<PackageInterfaceHandle>> = IndexMap::new();
        result_packages.insert(BString::from("all"), vec![]);
        result_packages.insert(BString::from("non-dev"), vec![]);
        result_packages.insert(BString::from("dev"), vec![]);

        for decision in decisions.decision_queue.iter() {
            let literal = decision.0;

            if literal > 0 {
                let package = pool.literal_to_package(literal);

                result_packages
                    .get_mut(bstr::B("all"))
                    .unwrap()
                    .push(package.clone());
                if !self.unlockable_map.contains_key(&package.get_id()) {
                    result_packages
                        .get_mut(bstr::B("non-dev"))
                        .unwrap()
                        .push(package.clone());
                }
            }
        }

        self.result_packages = result_packages;

        Ok(())
    }

    pub fn set_non_dev_packages(&mut self, extraction_result: &LockTransaction) {
        let packages = extraction_result.get_new_lock_packages(false, false);

        let non_dev = self
            .result_packages
            .shift_remove(b"non-dev".as_slice())
            .unwrap_or_default();
        self.result_packages.insert(BString::from("dev"), non_dev);
        self.result_packages
            .insert(BString::from("non-dev"), vec![]);

        let mut remaining_dev = self
            .result_packages
            .shift_remove(b"dev".as_slice())
            .unwrap_or_default();
        for package in &packages {
            let mut i = 0;
            while i < remaining_dev.len() {
                if package.get_name() == remaining_dev[i].get_name() {
                    let result_package = remaining_dev.remove(i);
                    self.result_packages
                        .get_mut(bstr::B("non-dev"))
                        .unwrap()
                        .push(result_package);
                } else {
                    i += 1;
                }
            }
        }
        self.result_packages
            .insert(BString::from("dev"), remaining_dev);
    }

    pub fn get_new_lock_packages(
        &self,
        dev_mode: bool,
        update_mirrors: bool,
    ) -> Vec<PackageInterfaceHandle> {
        let key = if dev_mode { "dev" } else { "non-dev" };
        let mut packages = vec![];

        let source = self
            .result_packages
            .get(bstr::B(key))
            .map(|v| v.as_slice())
            .unwrap_or_default();
        for package in source {
            if package.as_alias().is_some() {
                continue;
            }

            if update_mirrors && !self.present_map.contains_key(&package.ptr_id()) {
                let updated = self.update_mirror_and_urls(package.clone());
                packages.push(updated);
            } else {
                packages.push(package.clone());
            }
        }

        packages
    }

    fn update_mirror_and_urls(&self, package: PackageInterfaceHandle) -> PackageInterfaceHandle {
        for present_package in self.present_map.values() {
            if package.get_name() != present_package.get_name() {
                continue;
            }

            if package.get_version() != present_package.get_version() {
                continue;
            }

            if present_package.get_source_reference().is_none() {
                // dist-only packages keep their locked dist reference, except path repos whose metadata is local and always refreshed
                if present_package.get_dist_reference().is_none()
                    || present_package.get_dist_type().is_some_and(|t| t == "path")
                    || package.get_dist_type().is_some_and(|t| t == "path")
                {
                    continue;
                }
            } else if present_package.get_source_type() != package.get_source_type() {
                continue;
            } else if present_package.as_package().is_some() {
                present_package.set_source_url(package.get_source_url());
                present_package.set_source_mirrors(
                    package
                        .get_source_mirrors()
                        .map(std::rc::Rc::unwrap_or_clone),
                );
            }

            if present_package.get_dist_type() != package.get_dist_type() {
                return present_package.clone();
            }

            if let Some(dist_url) = package.get_dist_url()
                && let Some(dist_reference) = present_package.get_dist_reference()
            {
                if Some(&dist_reference) == package.get_dist_reference().as_ref() {
                    // same archive, so the new url (and checksum) can be used as is
                    present_package.set_dist_url(Some(dist_url));
                    if let Some(present_package) = present_package.as_rc().as_package() {
                        present_package.set_dist_sha1_checksum(package.get_dist_sha1_checksum());
                    }
                } else {
                    // update dist url if it is in a known format, if the reference can't be swapped the new url points at the new archive so the locked one is kept
                    if let Some((new_url, count)) = Package::replace_dist_url_reference(
                        dist_url.as_bstr(),
                        dist_reference.as_bstr(),
                    ) && count > 0
                        && Some(&new_url) != present_package.get_dist_url().as_ref()
                    {
                        present_package.set_dist_url(Some(new_url));
                        if let Some(present_package) = present_package.as_rc().as_package() {
                            // the checksum belonged to the archive at the old url
                            present_package.set_dist_sha1_checksum(None);
                        }
                    }
                }
            }
            present_package
                .set_dist_mirrors(package.get_dist_mirrors().map(std::rc::Rc::unwrap_or_clone));

            return present_package.clone();
        }

        package
    }

    pub fn get_aliases(
        &self,
        aliases: Vec<IndexMap<BString, BString>>,
    ) -> Vec<IndexMap<BString, BString>> {
        let mut used_aliases = vec![];
        let mut remaining_aliases = aliases;

        if let Some(all_packages) = self.result_packages.get(b"all".as_slice()) {
            for package in all_packages {
                if package.as_alias().is_some() {
                    let mut i = 0;
                    while i < remaining_aliases.len() {
                        if remaining_aliases[i]
                            .get(b"package".as_slice())
                            .map(|s| s.as_bstr())
                            == Some(package.get_name().as_bstr())
                        {
                            used_aliases.push(remaining_aliases.remove(i));
                        } else {
                            i += 1;
                        }
                    }
                }
            }
        }

        used_aliases.sort_by(|a, b| {
            let a_pkg = a
                .get(b"package".as_slice())
                .map(|s| s.as_bstr())
                .unwrap_or_default();
            let b_pkg = b
                .get(b"package".as_slice())
                .map(|s| s.as_bstr())
                .unwrap_or_default();
            a_pkg.cmp(b_pkg)
        });

        used_aliases
    }

    pub fn get_operations(&self) -> &Vec<std::rc::Rc<AnyOperation>> {
        self.inner.get_operations()
    }
}
