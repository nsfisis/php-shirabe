//! The methods a `Composer\Package\Locker` entity answers over RPC.

use crate::package::{__php_binding_locker_interface, LockerInterface};
use shirabe_php_binding_macros::php_entity;

php_entity! {
    handle: std::rc::Rc<dyn LockerInterface>,
    type_error: "a Locker",
    classes: {
        r"Composer\Package\Locker": {},
    },
    methods: {
        r"Composer\Package\Locker": {
            instance: {
                adapters: __php_binding_locker_interface,
                target: dyn LockerInterface,
                deref: |handle| &**handle,
            },
            unimplemented: [setRepositoryManager],
            refused: {
                getJsonFile: "JsonFile cannot cross the boundary",
                updateHash: "JsonFile cannot cross the boundary",
            },
        },
    },
}
