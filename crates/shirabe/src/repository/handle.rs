//! Shared handle over `RepositoryInterface`.

use crate::package::{BasePackageHandle, PackageInterfaceHandle};
use crate::repository::{
    FindPackageConstraint, InstalledRepositoryInterface, LoadPackagesResult, LockArrayRepository,
    PlatformRepository, ProviderInfo, RepositoryInterface, SearchResult,
};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_semver::constraint::AnyConstraint;

/// Shared reference to a repository. Corresponds to PHP `RepositoryInterface`.
#[derive(Debug, Clone)]
pub struct RepositoryInterfaceHandle(std::rc::Rc<dyn RepositoryInterface>);

/// Weak back-reference held by packages to the repository that owns them.
pub type RepositoryInterfaceWeakHandle = std::rc::Weak<dyn RepositoryInterface>;

impl RepositoryInterfaceHandle {
    /// Wraps a concrete repository in a shared handle and injects its own weak reference so that
    /// `add_package` can wire package -> repository back-references (PHP `setRepository($this)`).
    pub fn new<T: RepositoryInterface + 'static>(repository: T) -> Self {
        let rc: std::rc::Rc<dyn RepositoryInterface> = std::rc::Rc::new(repository);
        rc.set_self_handle(std::rc::Rc::downgrade(&rc));
        Self(rc)
    }

    pub fn from_rc(rc: std::rc::Rc<dyn RepositoryInterface>) -> Self {
        Self(rc)
    }

    pub fn as_rc(&self) -> &std::rc::Rc<dyn RepositoryInterface> {
        &self.0
    }

    pub fn downgrade(&self) -> RepositoryInterfaceWeakHandle {
        std::rc::Rc::downgrade(&self.0)
    }

    /// PHP `===` (reference identity).
    pub fn ptr_eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }

    /// Stable identity usable as a map key (PHP `spl_object_hash`).
    pub fn ptr_id(&self) -> usize {
        std::rc::Rc::as_ptr(&self.0) as *const () as usize
    }

    /// PHP `instanceof T` for a concrete repository type.
    pub fn is<T: RepositoryInterface + 'static>(&self) -> bool {
        self.0.as_any().is::<T>()
    }

    /// Downcasts the shared handle to a concrete repository type, preserving shared ownership.
    pub fn downcast_rc<T: RepositoryInterface + 'static>(&self) -> Option<std::rc::Rc<T>> {
        if self.0.as_any().is::<T>() {
            let rc = self.0.clone();
            let ptr = std::rc::Rc::into_raw(rc) as *const T;
            // SAFETY: is::<T>() proved the value is `T`, and handles are always allocated as
            // `Rc::new(concrete)` and then unsized, so the allocation is an `RcBox<T>`.
            Some(unsafe { std::rc::Rc::from_raw(ptr) })
        } else {
            None
        }
    }

    pub fn as_platform_repository(&self) -> Option<PlatformRepositoryHandle> {
        self.downcast_rc::<PlatformRepository>()
            .map(PlatformRepositoryHandle::from_rc)
    }

    pub fn count(&self) -> anyhow::Result<usize> {
        self.0.count()
    }

    pub fn get_repo_name(&self) -> anyhow::Result<BString> {
        self.0.get_repo_name()
    }

    pub fn get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        self.0.get_packages()
    }

    pub fn has_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<bool> {
        self.0.has_package(package)
    }

    pub fn find_package(
        &self,
        name: &BStr,
        constraint: FindPackageConstraint,
    ) -> anyhow::Result<Option<BasePackageHandle>> {
        self.0.find_package(name, constraint)
    }

    pub fn find_packages(
        &self,
        name: &BStr,
        constraint: Option<FindPackageConstraint>,
    ) -> anyhow::Result<Vec<BasePackageHandle>> {
        self.0.find_packages(name, constraint)
    }

    pub fn load_packages(
        &self,
        package_name_map: IndexMap<BString, Option<AnyConstraint>>,
        acceptable_stabilities: IndexMap<BString, i64>,
        stability_flags: IndexMap<BString, i64>,
        already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadPackagesResult> {
        self.0.load_packages(
            package_name_map,
            acceptable_stabilities,
            stability_flags,
            already_loaded,
        )
    }

    pub fn search(
        &self,
        query: BString,
        mode: i64,
        r#type: Option<BString>,
    ) -> anyhow::Result<Vec<SearchResult>> {
        self.0.search(query, mode, r#type)
    }

    pub fn get_providers(
        &self,
        package_name: BString,
    ) -> anyhow::Result<IndexMap<BString, ProviderInfo>> {
        self.0.get_providers(package_name)
    }

    // --- InstalledRepositoryInterface helpers (valid only when the wrapped repository is one) ---

    /// PHP `$repository instanceof InstalledRepositoryInterface`.
    pub fn is_installed_repository_interface(&self) -> bool {
        self.0.as_installed_repository_interface().is_some()
    }

    pub fn is_fresh(&self) -> anyhow::Result<bool> {
        match self.0.as_installed_repository_interface() {
            Some(r) => r.is_fresh(),
            None => Ok(false),
        }
    }

    pub fn get_dev_mode(&self) -> anyhow::Result<Option<bool>> {
        match self.0.as_installed_repository_interface() {
            Some(r) => r.get_dev_mode(),
            None => Ok(None),
        }
    }

    pub fn get_canonical_packages(&self) -> anyhow::Result<Vec<PackageInterfaceHandle>> {
        match self.0.as_installed_repository_interface() {
            Some(r) => r.get_canonical_packages(),
            None => Ok(Vec::new()),
        }
    }

    pub fn get_dev_package_names(&self) -> anyhow::Result<Vec<BString>> {
        match self.0.as_installed_repository_interface() {
            Some(r) => r.get_dev_package_names(),
            None => Ok(Vec::new()),
        }
    }

    pub fn set_dev_package_names(&self, dev_package_names: Vec<BString>) -> anyhow::Result<()> {
        if let Some(r) = self.0.as_installed_repository_interface() {
            r.set_dev_package_names(dev_package_names)?;
        }
        Ok(())
    }
}

/// Shared handle over a repository known to implement `InstalledRepositoryInterface`.
#[derive(Debug, Clone)]
pub struct InstalledRepositoryInterfaceHandle(std::rc::Rc<dyn RepositoryInterface>);

impl InstalledRepositoryInterfaceHandle {
    pub fn new<T: RepositoryInterface + 'static>(repository: T) -> Self {
        Self::from_repository_handle(&RepositoryInterfaceHandle::new(repository))
    }

    /// PHP has no counterpart for this narrowing: parameters typed
    /// `InstalledRepositoryInterface` simply receive such an instance. Handing over a
    /// repository that is not one is a programming error.
    pub fn from_repository_handle(handle: &RepositoryInterfaceHandle) -> Self {
        assert!(
            handle.is_installed_repository_interface(),
            "repository does not implement InstalledRepositoryInterface"
        );
        Self(handle.as_rc().clone())
    }

    pub fn as_repository_handle(&self) -> RepositoryInterfaceHandle {
        RepositoryInterfaceHandle::from_rc(self.0.clone())
    }

    /// PHP `===` (reference identity).
    pub fn ptr_eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }

    /// Stable identity usable as a map key (PHP `spl_object_hash`).
    pub fn ptr_id(&self) -> usize {
        std::rc::Rc::as_ptr(&self.0) as *const () as usize
    }
}

impl std::ops::Deref for RepositoryInterfaceHandle {
    type Target = dyn RepositoryInterface;

    fn deref(&self) -> &(dyn RepositoryInterface + 'static) {
        &*self.0
    }
}

impl std::ops::Deref for InstalledRepositoryInterfaceHandle {
    type Target = dyn InstalledRepositoryInterface;

    fn deref(&self) -> &(dyn InstalledRepositoryInterface + 'static) {
        self.0
            .as_installed_repository_interface()
            .expect("checked at handle construction")
    }
}

impl PartialEq for RepositoryInterfaceHandle {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for RepositoryInterfaceHandle {}

impl std::hash::Hash for RepositoryInterfaceHandle {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.ptr_id().hash(state);
    }
}

/// Typed shared handle over `LockArrayRepository`.
#[derive(Debug, Clone)]
pub struct LockArrayRepositoryHandle(std::rc::Rc<LockArrayRepository>);

impl LockArrayRepositoryHandle {
    pub fn new(repository: LockArrayRepository) -> Self {
        let rc: std::rc::Rc<LockArrayRepository> = std::rc::Rc::new(repository);
        let rc_dyn: std::rc::Rc<dyn RepositoryInterface> = rc.clone();
        rc.set_self_handle(std::rc::Rc::downgrade(&rc_dyn));
        Self(rc)
    }

    pub fn from_rc(rc: std::rc::Rc<LockArrayRepository>) -> Self {
        Self(rc)
    }

    pub fn as_rc(&self) -> &std::rc::Rc<LockArrayRepository> {
        &self.0
    }

    pub fn add_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<()> {
        self.0.add_package(package)
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }

    pub fn ptr_id(&self) -> usize {
        std::rc::Rc::as_ptr(&self.0) as *const () as usize
    }
}

impl From<LockArrayRepositoryHandle> for RepositoryInterfaceHandle {
    fn from(h: LockArrayRepositoryHandle) -> Self {
        let rc: std::rc::Rc<dyn RepositoryInterface> = h.0;
        RepositoryInterfaceHandle::from_rc(rc)
    }
}

impl std::ops::Deref for LockArrayRepositoryHandle {
    type Target = LockArrayRepository;

    fn deref(&self) -> &LockArrayRepository {
        &self.0
    }
}

impl PartialEq for LockArrayRepositoryHandle {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for LockArrayRepositoryHandle {}

impl std::hash::Hash for LockArrayRepositoryHandle {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.ptr_id().hash(state);
    }
}

/// Typed shared handle over `PlatformRepository`.
#[derive(Debug, Clone)]
pub struct PlatformRepositoryHandle(std::rc::Rc<PlatformRepository>);

impl PlatformRepositoryHandle {
    pub fn new(repository: PlatformRepository) -> Self {
        let rc: std::rc::Rc<PlatformRepository> = std::rc::Rc::new(repository);
        let rc_dyn: std::rc::Rc<dyn RepositoryInterface> = rc.clone();
        rc.set_self_handle(std::rc::Rc::downgrade(&rc_dyn));
        Self(rc)
    }

    pub fn from_rc(rc: std::rc::Rc<PlatformRepository>) -> Self {
        Self(rc)
    }

    pub fn as_rc(&self) -> &std::rc::Rc<PlatformRepository> {
        &self.0
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }

    pub fn ptr_id(&self) -> usize {
        std::rc::Rc::as_ptr(&self.0) as *const () as usize
    }
}

impl From<PlatformRepositoryHandle> for RepositoryInterfaceHandle {
    fn from(h: PlatformRepositoryHandle) -> Self {
        let rc: std::rc::Rc<dyn RepositoryInterface> = h.0;
        RepositoryInterfaceHandle::from_rc(rc)
    }
}

impl std::ops::Deref for PlatformRepositoryHandle {
    type Target = PlatformRepository;

    fn deref(&self) -> &PlatformRepository {
        &self.0
    }
}

impl PartialEq for PlatformRepositoryHandle {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for PlatformRepositoryHandle {}

impl std::hash::Hash for PlatformRepositoryHandle {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.ptr_id().hash(state);
    }
}
