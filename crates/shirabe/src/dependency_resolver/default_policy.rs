//! ref: composer/src/Composer/DependencyResolver/DefaultPolicy.php sha1:84944e2fd1ab5d0f216bef7e240f7e7c4e094b8a

use crate::dependency_resolver::{PolicyInterface, Pool};
use crate::package::{BasePackageHandle, stability_priority};
use crate::util::Platform;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{CmpOp, ToPhpString, bformat, boolval, implode};
use shirabe_semver::CompilingMatcher;
use shirabe_semver::constraint::SimpleConstraint;

#[derive(Debug)]
pub struct DefaultPolicy {
    prefer_stable: bool,
    prefer_lowest: bool,
    prefer_dev_over_prerelease: bool,
    preferred_versions: Option<IndexMap<BString, BString>>,
    preferred_package_result_cache_per_pool:
        std::cell::RefCell<IndexMap<i64, IndexMap<BString, Vec<i64>>>>,
    sorting_cache_per_pool: std::cell::RefCell<IndexMap<i64, IndexMap<BString, i64>>>,
}

impl DefaultPolicy {
    pub fn new(
        prefer_stable: bool,
        prefer_lowest: bool,
        preferred_versions: Option<IndexMap<BString, BString>>,
    ) -> Self {
        Self {
            prefer_stable,
            prefer_lowest,
            preferred_versions,
            prefer_dev_over_prerelease: boolval(&Platform::get_env(
                "COMPOSER_PREFER_DEV_OVER_PRERELEASE",
            )),
            preferred_package_result_cache_per_pool: std::cell::RefCell::new(IndexMap::new()),
            sorting_cache_per_pool: std::cell::RefCell::new(IndexMap::new()),
        }
    }

    pub fn compare_by_priority(
        &self,
        pool: &Pool,
        a: BasePackageHandle,
        b: BasePackageHandle,
        required_package: Option<BString>,
        ignore_replace: bool,
    ) -> i64 {
        if a.get_name() == b.get_name() {
            let a_aliased = a.as_alias().is_some();
            let b_aliased = b.as_alias().is_some();
            if a_aliased && !b_aliased {
                return -1;
            }
            if !a_aliased && b_aliased {
                return 1;
            }
        }

        if !ignore_replace {
            if self.replaces(a.clone(), b.clone()) {
                return 1;
            }
            if self.replaces(b.clone(), a.clone()) {
                return -1;
            }

            if let Some(ref required_package) = required_package
                && let Some(pos) = required_package.find("/")
            {
                let required_vendor = &required_package[..pos];
                let a_is_same_vendor = a.get_name().starts_with(required_vendor.as_bytes());
                let b_is_same_vendor = b.get_name().starts_with(required_vendor.as_bytes());
                if b_is_same_vendor != a_is_same_vendor {
                    return if a_is_same_vendor { -1 } else { 1 };
                }
            }
        }

        if a.id() == b.id() {
            return 0;
        }

        if a.id() < b.id() { -1 } else { 1 }
    }

    fn group_literals_by_name(&self, pool: &Pool, literals: &[i64]) -> IndexMap<BString, Vec<i64>> {
        let mut packages: IndexMap<BString, Vec<i64>> = IndexMap::new();
        for &literal in literals {
            let package_name = BString::from(&pool.literal_to_package(literal).get_name()[..]);
            packages.entry(package_name).or_default().push(literal);
        }
        packages
    }

    fn prune_to_best_version(&self, pool: &Pool, literals: Vec<i64>) -> anyhow::Result<Vec<i64>> {
        if let Some(ref preferred_versions) = self.preferred_versions {
            let name = BString::from(&pool.literal_to_package(literals[0]).get_name()[..]);
            if let Some(preferred_version) = preferred_versions.get(&name) {
                let best_literals: Vec<i64> = literals
                    .iter()
                    .copied()
                    .filter(|&literal| {
                        pool.literal_to_package(literal).get_version() == *preferred_version
                    })
                    .collect();
                if !best_literals.is_empty() {
                    return Ok(best_literals);
                }
            }
        }

        let operator = BStr::new(if self.prefer_lowest { "<" } else { ">" });
        let mut best_literals = vec![literals[0]];
        let mut best_package = pool.literal_to_package(literals[0]);
        for (i, &literal) in literals.iter().enumerate() {
            if i == 0 {
                continue;
            }
            let package = pool.literal_to_package(literal);
            if self.version_compare(package.clone(), best_package.clone(), operator)? {
                best_package = package;
                best_literals = vec![literal];
            } else if self.version_compare(
                package.clone(),
                best_package.clone(),
                BStr::new("=="),
            )? {
                best_literals.push(literal);
            }
        }
        Ok(best_literals)
    }

    fn prune_remote_aliases(&self, pool: &Pool, literals: Vec<i64>) -> Vec<i64> {
        let mut has_local_alias = false;

        for &literal in &literals {
            let package = pool.literal_to_package(literal);
            if let Some(alias_pkg) = package.as_alias()
                && alias_pkg.is_root_package_alias()
            {
                has_local_alias = true;
                break;
            }
        }

        if !has_local_alias {
            return literals;
        }

        let mut selected = vec![];
        for &literal in &literals {
            let package = pool.literal_to_package(literal);
            if let Some(alias_pkg) = package.as_alias()
                && alias_pkg.is_root_package_alias()
            {
                selected.push(literal);
            }
        }
        selected
    }

    fn replaces(&self, source: BasePackageHandle, target: BasePackageHandle) -> bool {
        for link in source.get_replaces().values() {
            if link.get_target() == target.get_name().as_bstr() {
                return true;
            }
        }
        false
    }
}

impl PolicyInterface for DefaultPolicy {
    fn version_compare(
        &self,
        a: BasePackageHandle,
        b: BasePackageHandle,
        operator: &BStr,
    ) -> anyhow::Result<bool> {
        if self.prefer_stable {
            let stab_a = a.get_stability();
            let stab_b = b.get_stability();
            if stab_a != stab_b {
                let (mut stab_a, mut stab_b) = (stab_a, stab_b);
                if self.prefer_lowest
                    && self.prefer_dev_over_prerelease
                    && "stable" != stab_a
                    && "stable" != stab_b
                {
                    if stab_a == "dev" {
                        stab_a = BString::from("stable");
                    }
                    if stab_b == "dev" {
                        stab_b = BString::from("stable");
                    }
                }
                return Ok(stability_priority(&stab_a).unwrap_or(0)
                    < stability_priority(&stab_b).unwrap_or(0));
            }
        }

        if (a.is_dev() && a.get_version().starts_with(b"dev-"))
            || (b.is_dev() && b.get_version().starts_with(b"dev-"))
        {
            let constraint = SimpleConstraint::new(operator, b.get_version(), None);
            let version = SimpleConstraint::new("==", a.get_version(), None);
            return Ok(constraint.match_specific(&version, true));
        }

        Ok(CompilingMatcher::r#match(
            &SimpleConstraint::new(operator, b.get_version(), None).into(),
            CmpOp::Eq,
            a.get_version(),
        ))
    }

    fn select_preferred_packages(
        &self,
        pool: &Pool,
        mut literals: Vec<i64>,
        required_package: Option<BString>,
    ) -> anyhow::Result<Vec<i64>> {
        literals.sort();
        let result_cache_key = bformat!(
            "{}:{}",
            implode(
                ",",
                &literals
                    .iter()
                    .map(|l| l.to_php_string())
                    .collect::<Vec<_>>()
            ),
            required_package.clone().unwrap_or_default()
        );
        let pool_id = pool as *const Pool as i64;

        {
            let cache = self.preferred_package_result_cache_per_pool.borrow();
            if let Some(pool_cache) = cache.get(&pool_id)
                && let Some(cached) = pool_cache.get(&result_cache_key)
            {
                return Ok(cached.clone());
            }
        }

        let mut packages = self.group_literals_by_name(pool, &literals);

        for name_literals in packages.values_mut() {
            name_literals.sort_by(|&a, &b| {
                let cache_key =
                    bformat!("i{a}.{b}:{}", required_package.clone().unwrap_or_default());
                {
                    let cache = self.sorting_cache_per_pool.borrow();
                    if let Some(pool_cache) = cache.get(&pool_id)
                        && let Some(&result) = pool_cache.get(&cache_key)
                    {
                        return result.cmp(&0);
                    }
                }
                let result = self.compare_by_priority(
                    pool,
                    pool.literal_to_package(a),
                    pool.literal_to_package(b),
                    required_package.clone(),
                    true,
                );
                self.sorting_cache_per_pool
                    .borrow_mut()
                    .entry(pool_id)
                    .or_default()
                    .insert(cache_key, result);
                result.cmp(&0)
            });
        }

        for sorted_literals in packages.values_mut() {
            *sorted_literals = self.prune_to_best_version(pool, sorted_literals.clone())?;
            *sorted_literals = self.prune_remote_aliases(pool, sorted_literals.clone());
        }

        let mut selected: Vec<i64> = packages.into_values().flatten().collect();

        selected.sort_by(|&a, &b| {
            let cache_key = bformat!("{a}.{b}:{}", required_package.clone().unwrap_or_default());
            {
                let cache = self.sorting_cache_per_pool.borrow();
                if let Some(pool_cache) = cache.get(&pool_id)
                    && let Some(&result) = pool_cache.get(&cache_key)
                {
                    return result.cmp(&0);
                }
            }
            let result = self.compare_by_priority(
                pool,
                pool.literal_to_package(a),
                pool.literal_to_package(b),
                required_package.clone(),
                false,
            );
            self.sorting_cache_per_pool
                .borrow_mut()
                .entry(pool_id)
                .or_default()
                .insert(cache_key, result);
            result.cmp(&0)
        });

        self.preferred_package_result_cache_per_pool
            .borrow_mut()
            .entry(pool_id)
            .or_default()
            .insert(result_cache_key, selected.clone());
        Ok(selected)
    }
}
