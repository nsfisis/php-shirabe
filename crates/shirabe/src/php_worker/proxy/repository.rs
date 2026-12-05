//! `RepositoryInterface` adapter for a repository living in the PHP child process.

use crate::package::{BasePackageHandle, PackageInterfaceHandle};
use crate::php_worker::call::PhpCall;
use crate::php_worker::codec::constraint_to_rpc_value;
use crate::php_worker::context;
use crate::repository::{
    FindPackageConstraint, LoadPackagesResult, ProviderInfo, RepositoryInterface,
    RepositoryInterfaceHandle, SearchResult,
};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_rpc::{PhpEntityHandle, RpcValue, ToRpcValue as _};
use shirabe_php_shim::{LogicException, PhpClass, bformat};
use shirabe_semver::constraint::AnyConstraint;

/// `RepositoryInterface` adapter for a repository plugin code constructed: a repository of a
/// second Composer instance built with `Factory::createComposer()`, handed to the Rust side with
/// a package it holds (`setRepository()`). Every call is forwarded as a `CallMethod` RPC.
#[derive(Debug)]
pub struct PhpRepositoryProxy {
    handle: PhpEntityHandle,
}

impl PhpRepositoryProxy {
    fn call<R: shirabe_php_rpc::FromRpcValue>(
        &self,
        method: &[u8],
        args: Vec<RpcValue>,
    ) -> anyhow::Result<R> {
        PhpCall::Method(&self.handle, BStr::new(method)).run(args)
    }

    pub(crate) fn php_handle(&self) -> &PhpEntityHandle {
        &self.handle
    }
}

fn find_package_constraint_value(constraint: FindPackageConstraint) -> RpcValue {
    match constraint {
        FindPackageConstraint::String(constraint) => RpcValue::String(constraint),
        FindPackageConstraint::Constraint(constraint) => constraint_to_rpc_value(constraint),
    }
}

impl PhpClass for PhpRepositoryProxy {
    fn php_class_name(&self) -> &BStr {
        self.handle.class()
    }
}

impl RepositoryInterface for PhpRepositoryProxy {
    fn count(&self) -> anyhow::Result<usize> {
        let count: i64 = self.call(b"count", vec![])?;
        Ok(usize::try_from(count)?)
    }

    fn has_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<bool> {
        self.call(b"hasPackage", vec![package.to_rpc_value()])
    }

    fn find_package(
        &self,
        name: &BStr,
        constraint: FindPackageConstraint,
    ) -> anyhow::Result<Option<BasePackageHandle>> {
        self.call(
            b"findPackage",
            vec![
                RpcValue::string(name),
                find_package_constraint_value(constraint),
            ],
        )
    }

    fn find_packages(
        &self,
        name: &BStr,
        constraint: Option<FindPackageConstraint>,
    ) -> anyhow::Result<Vec<BasePackageHandle>> {
        self.call(
            b"findPackages",
            vec![
                RpcValue::string(name),
                constraint.map_or(RpcValue::Null, find_package_constraint_value),
            ],
        )
    }

    fn get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        self.call(b"getPackages", vec![])
    }

    fn load_packages(
        &self,
        package_name_map: IndexMap<BString, Option<AnyConstraint>>,
        acceptable_stabilities: IndexMap<BString, i64>,
        stability_flags: IndexMap<BString, i64>,
        already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadPackagesResult> {
        // TODO(plugin): the arguments and the answer of `loadPackages()` have no codec yet.
        let _ = (
            package_name_map,
            acceptable_stabilities,
            stability_flags,
            already_loaded,
        );
        Err(unavailable(BStr::new("loadPackages")))
    }

    fn search(
        &self,
        query: BString,
        mode: i64,
        r#type: Option<BString>,
    ) -> anyhow::Result<Vec<SearchResult>> {
        // TODO(plugin): the answer of `search()` has no codec yet.
        let _ = (query, mode, r#type);
        Err(unavailable(BStr::new("search")))
    }

    fn get_providers(
        &self,
        package_name: BString,
    ) -> anyhow::Result<IndexMap<BString, ProviderInfo>> {
        // TODO(plugin): the answer of `getProviders()` has no codec yet.
        let _ = package_name;
        Err(unavailable(BStr::new("getProviders")))
    }

    fn get_repo_name(&self) -> anyhow::Result<BString> {
        self.call(b"getRepoName", vec![])
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

fn unavailable(method: &BStr) -> anyhow::Error {
    LogicException::new(bformat!(
        "{method}() of a repository plugin code constructed cannot be called from the Rust side yet"
    ))
    .into()
}

/// The adapter for a repository plugin code constructed, building it on first sight.
pub(crate) fn php_repository_proxy(handle: &PhpEntityHandle) -> RepositoryInterfaceHandle {
    context::with(|context| {
        let mut proxies = context.repository_proxies.borrow_mut();
        if let Some(existing) = proxies.get(handle) {
            return existing.clone();
        }
        let proxy = RepositoryInterfaceHandle::from_rc(std::rc::Rc::new(PhpRepositoryProxy {
            handle: handle.clone(),
        }));
        proxies.insert(handle.clone(), proxy.clone());
        proxy
    })
}
