//! The methods a `Composer\Repository\RepositoryManager` entity answers over RPC.

use crate::repository::{__php_binding_repository_manager_interface, RepositoryManagerInterface};
use shirabe_php_binding_macros::php_entity;

// TODO(plugin): the remaining RepositoryManager surface is widened on demand.
php_entity! {
    handle: std::rc::Rc<dyn RepositoryManagerInterface>,
    type_error: "a RepositoryManager",
    classes: {
        r"Composer\Repository\RepositoryManager": {},
    },
    methods: {
        r"Composer\Repository\RepositoryManager": {
            instance: {
                adapters: __php_binding_repository_manager_interface,
                target: dyn RepositoryManagerInterface,
                deref: |rm| &**rm,
            },
            unimplemented: [
                addRepository,
                createRepository,
                findPackage,
                findPackages,
                getRepositories,
                prependRepository,
                removeRestorableHttpHeaders,
                restoreHttpHeaders,
                setLocalRepository,
                setRepositoryClass,
            ],
        },
    },
}
