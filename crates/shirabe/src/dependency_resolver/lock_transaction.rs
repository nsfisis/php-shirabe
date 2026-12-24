//! ref: composer/src/Composer/DependencyResolver/LockTransaction.php sha1:cbef50f67134c642498d5c8169d2605da0bd0b8a

use crate::dependency_resolver::operation::AnyOperation;
use crate::dependency_resolver::{Decisions, Pool, Transaction};
use crate::package::PackageInterfaceHandle;
use crate::package::loader::ValidatingArrayLoader;
use bstr::{BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    PregMatches, ToPhpString, bformat, php_regex, preg_is_match, preg_replace_callback,
};

#[derive(Debug)]
pub struct LockTransaction {
    inner: Transaction,
    /// packages in current lock file, platform repo or otherwise present
    /// Indexed by spl_object_hash
    present_map: IndexMap<BString, PackageInterfaceHandle>,
    /// Packages which cannot be mapped, platform repo, root package, other fixed repos
    /// Indexed by package id
    unlockable_map: IndexMap<i64, PackageInterfaceHandle>,
    result_packages: IndexMap<BString, Vec<PackageInterfaceHandle>>,
}

impl LockTransaction {
    pub fn new(
        pool: &Pool,
        present_map: IndexMap<BString, PackageInterfaceHandle>,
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
        let present: Vec<PackageInterfaceHandle> = this.present_map.values().cloned().collect();
        this.inner = Transaction::new(present, all);
        Ok(this)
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

                ValidatingArrayLoader::validate_package(&package)?;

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

            if update_mirrors
                && !self
                    .present_map
                    .contains_key(package.ptr_id().to_php_string().as_bytes())
            {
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
                continue;
            }

            if present_package.get_source_type() != package.get_source_type() {
                continue;
            }

            if present_package.as_package().is_some() {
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

            if package.get_dist_url().is_some()
                && present_package.get_dist_reference().is_some()
                && preg_is_match(
                    php_regex!(
                        r"{^https?://(?:(?:www\.)?bitbucket\.org|(api\.)?github\.com|(?:www\.)?gitlab\.com)/}i"
                    ),
                    package.get_dist_url().unwrap(),
                )
            {
                // Regex pattern compatibility:
                // The `regex` crate has no look-around, so `(?<=/|sha=)[a-f0-9]{40}(?=/|$)` is
                // rewritten to capture the boundary delimiters instead of asserting them, and the
                // callback re-emits them around the replaced reference. Unlike the zero-width
                // lookaround, the capturing version consumes its boundary delimiter, so two
                // 40-hex SHAs sharing a single `/` between them would not both match; harmless
                // here since a dist URL never carries more than one SHA reference.
                let dist_reference = present_package.get_dist_reference().unwrap();
                let new_dist_url = BString::from(
                    &preg_replace_callback(
                        php_regex!(r"{(/|sha=)[a-f0-9]{40}(/|$)}i"),
                        |m: &PregMatches| -> anyhow::Result<BString> {
                            let get = |i: usize| -> BString {
                                bstr::BString::from(m.get(i).unwrap_or_default())
                            };
                            Ok(bformat!("{}{dist_reference}{}", get(1), get(2)))
                        },
                        &package.get_dist_url().unwrap(),
                    )
                    .expect("the replacement callback cannot fail")[..],
                );
                present_package.set_dist_url(Some(new_dist_url));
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
