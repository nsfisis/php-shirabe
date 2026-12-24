//! The methods a `Composer\Repository\RepositoryInterface` entity answers over RPC.

use crate::package::PackageInterfaceHandle;
use crate::php_worker::codec::constraint_from_rpc_value;
use crate::php_worker::proxy::{PhpRepositoryProxy, php_repository_proxy};
use crate::php_worker::rpc::entities::package::package_value;
use crate::php_worker::rpc::entity::Call;
use crate::repository::{
    FindPackageConstraint, RepositoryInterfaceHandle, WritableRepositoryInterface,
};
use bstr::{BStr, BString, ByteSlice as _};
use shirabe_php_binding_macros::php_entity;
use shirabe_php_rpc::codec::DecodeError;
use shirabe_php_rpc::{PhpEntityHandle, PhpThrow, RpcValue, ToRpcValue};
use shirabe_php_shim::bformat;

// TODO(plugin): the remaining RepositoryInterface surface is widened on demand.
php_entity! {
    handle: RepositoryInterfaceHandle,
    type_error: "a repository",
    identity: |repository| std::rc::Rc::as_ptr(repository.as_rc()) as *const (),
    class_of: |repository| match repository.php_class_name().as_bytes() {
        br"Composer\Repository\InstalledFilesystemRepository" => {
            Ok(br"Composer\Repository\InstalledFilesystemRepository")
        }
        br"Composer\Repository\InstalledArrayRepository" => {
            Ok(br"Composer\Repository\InstalledArrayRepository")
        }
        br"Composer\Repository\LockArrayRepository" => {
            Ok(br"Composer\Repository\LockArrayRepository")
        }
        class => Err(PhpThrow::runtime(bformat!(
            // TODO(plugin): the remaining repository classes get stubs on demand.
            "no proxy stub class is available for the repository {} over RPC yet",
            BStr::new(class)
        ))),
    },
    classes: {
        r"Composer\Repository\ArrayRepository": { ancestor: true },
        r"Composer\Repository\WritableArrayRepository": { ancestor: true },
        r"Composer\Repository\FilesystemRepository": { ancestor: true },
        r"Composer\Repository\InstalledArrayRepository": {},
        r"Composer\Repository\InstalledFilesystemRepository": {},
        r"Composer\Repository\LockArrayRepository": {},
    },
    methods: {
        r"Composer\Repository\RepositoryInterface": {
            handwritten: { module: self },
            unimplemented: [getProviders, getRepoName, loadPackages, search],
        },
        r"Composer\Repository\ArrayRepository": {
            handwritten: { module: self },
            unimplemented: [count],
        },
        r"Composer\Repository\WritableRepositoryInterface": {
            handwritten: { module: self },
            unimplemented: [reload, setDevPackageNames, write],
        },
        r"Composer\Repository\WritableArrayRepository": {
            unimplemented: [getDevMode],
        },
        r"Composer\Repository\FilesystemRepository": {
            unimplemented: [setRepositoryManager],
        },
        r"Composer\Repository\LockArrayRepository": {
            handwritten: { module: self, members: [getCanonicalPackages] },
        },
        r"Composer\Repository\InstalledRepositoryInterface": {
            unimplemented: [getDevMode, isFresh],
        },
    },
    handlers: { php_object: php_object, from_php_object: from_php_object },
}

/// The adapter of a repository plugin code constructed.
fn from_php_object(
    handle: &PhpEntityHandle,
) -> Result<Option<RepositoryInterfaceHandle>, DecodeError> {
    Ok(handle
        .implements()
        .iter()
        .any(|interface| interface == r"Composer\Repository\RepositoryInterface")
        .then(|| php_repository_proxy(handle)))
}

/// The repository plugin code constructed that a repository is the adapter of.
fn php_object(repository: &RepositoryInterfaceHandle) -> Option<PhpEntityHandle> {
    repository
        .as_any()
        .downcast_ref::<PhpRepositoryProxy>()
        .map(|proxy| proxy.php_handle().clone())
}

/// `string|ConstraintInterface|null`, the constraint `findPackage`/`findPackages` take.
fn find_package_constraint(
    call: &Call<'_>,
    position: usize,
) -> Result<Option<FindPackageConstraint>, PhpThrow> {
    match call.args().get(position) {
        None | Some(RpcValue::Null) => Ok(None),
        Some(RpcValue::String(constraint)) => {
            Ok(Some(FindPackageConstraint::String(constraint.clone())))
        }
        Some(value) => constraint_from_rpc_value(value)
            .map(|constraint| Some(FindPackageConstraint::Constraint(constraint)))
            .map_err(|throw| call.arg_throw(position, throw)),
    }
}

/// Runs `f` on the writable repository behind `repository`. `ArrayRepository` declares
/// `addPackage()`/`removePackage()` itself, but the Rust model gives only the writable
/// repositories a way to add one.
fn with_writable<T>(
    repository: &RepositoryInterfaceHandle,
    call: &Call<'_>,
    f: impl FnOnce(&dyn WritableRepositoryInterface) -> T,
) -> Result<T, PhpThrow> {
    let writable = repository
        .as_writable_repository_interface()
        .ok_or_else(|| {
            PhpThrow::runtime(bformat!(
                "the repository behind this handle is not writable, so `{}` cannot be called on it",
                call.method()
            ))
        })?;
    Ok(f(writable))
}

fn has_package(
    repository: &RepositoryInterfaceHandle,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let package = call.arg::<PackageInterfaceHandle>(0)?;
    let has = repository.has_package(package).map_err(call.failed())?;
    Ok(has.to_rpc_value())
}

fn add_package(
    repository: &RepositoryInterfaceHandle,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let package = call.arg::<PackageInterfaceHandle>(0)?;
    with_writable(repository, call, |writable| writable.add_package(package))?
        .map_err(call.failed())?;
    Ok(RpcValue::Null)
}

fn remove_package(
    repository: &RepositoryInterfaceHandle,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let package = call.arg::<PackageInterfaceHandle>(0)?;
    with_writable(repository, call, |writable| {
        writable.remove_package(package)
    })?
    .map_err(call.failed())?;
    Ok(RpcValue::Null)
}

fn get_packages(
    repository: &RepositoryInterfaceHandle,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let packages = repository.get_packages().map_err(call.failed())?;
    Ok(RpcValue::List(
        packages
            .iter()
            .map(|package| package_value(package.as_rc()))
            .collect::<Result<_, _>>()?,
    ))
}

fn find_package(
    repository: &RepositoryInterfaceHandle,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let name = call.arg::<BString>(0)?;
    let constraint = find_package_constraint(call, 1)?.ok_or_else(|| {
        call.arg_throw(
            1,
            DecodeError::new("expected a constraint string or object, got null"),
        )
    })?;
    let package = repository
        .find_package(name.as_bstr(), constraint)
        .map_err(call.failed())?;
    match package {
        Some(package) => package_value(package.as_rc()),
        None => Ok(RpcValue::Null),
    }
}

fn find_packages(
    repository: &RepositoryInterfaceHandle,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let name = call.arg::<BString>(0)?;
    let constraint = find_package_constraint(call, 1)?;
    let packages = repository
        .find_packages(name.as_bstr(), constraint)
        .map_err(call.failed())?;
    Ok(RpcValue::List(
        packages
            .iter()
            .map(|package| package_value(package.as_rc()))
            .collect::<Result<_, _>>()?,
    ))
}

fn get_canonical_packages(
    repository: &RepositoryInterfaceHandle,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let packages = repository
        .as_writable_repository_interface()
        .expect("only a writable repository crosses as a WritableArrayRepository")
        .get_canonical_packages()
        .map_err(call.failed())?;
    Ok(packages.to_rpc_value())
}

fn get_dev_package_names(
    repository: &RepositoryInterfaceHandle,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    Ok(repository
        .as_writable_repository_interface()
        .expect("only a writable repository crosses as a WritableArrayRepository")
        .get_dev_package_names()
        .map_err(call.failed())?
        .to_rpc_value())
}
