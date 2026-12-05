//! The methods a `Composer\Config` entity answers over RPC.

use crate::config::{__php_binding_config, __php_properties_config, Config};
use crate::io::IOInterface;
use crate::php_worker::rpc::entity::{Call, PropertyAccess};
use bstr::{BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_binding_macros::php_entity;
use shirabe_php_rpc::{PhpThrow, RpcValue};
use shirabe_php_shim::PhpMixed;

// TODO(plugin): the config-source surface (getConfigSource / setAuthConfigSource / ...) needs
// proxy stubs for ConfigSourceInterface implementations.
php_entity! {
    handle: std::rc::Rc<Config>,
    type_error: "a Config",
    classes: {
        r"Composer\Config": {},
    },
    methods: {
        r"Composer\Config": {
            instance: {
                adapters: __php_binding_config,
                target: Config,
                deref: |config| &**config,
            },
            handwritten: { module: self, members: [prohibitUrlByConfig] },
            unimplemented: [
                getAuthConfigSource,
                getConfigSource,
                getLocalAuthConfigSource,
                setAuthConfigSource,
                setBaseDir,
                setConfigSource,
                setLocalAuthConfigSource,
            ],
        },
    },
    handlers: { property_table: property },
}

fn property(
    config: &std::rc::Rc<Config>,
    access: &PropertyAccess<'_>,
) -> Option<Result<RpcValue, PhpThrow>> {
    __php_properties_config::property(config, access)
}

fn prohibit_url_by_config(
    config: &std::rc::Rc<Config>,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let url = call.arg::<BString>(0)?;
    let io = call.optional_entity::<std::rc::Rc<dyn IOInterface>>(1)?;
    let repo_options = call.arg::<IndexMap<BString, PhpMixed>>(2)?;
    config
        .prohibit_url_by_config(url.as_bstr(), io, &repo_options)
        .map_err(call.failed())?;
    Ok(RpcValue::Null)
}
