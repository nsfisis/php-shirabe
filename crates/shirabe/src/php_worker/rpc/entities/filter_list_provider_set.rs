//! The methods a `Composer\FilterList\FilterListProvider\FilterListProviderSet` entity answers
//! over RPC.

use crate::filter_list::filter_list_provider::{
    FilterListProvider, FilterListProviderSet, UrlSourceFilterListProvider,
};
use crate::package::PackageInterfaceHandle;
use crate::php_worker::codec::filter_lists_to_rpc_value;
use crate::php_worker::rpc::binding::{FromRpcArg, decode_arg};
use crate::php_worker::rpc::entity::{Call, EntityArg};
use crate::repository::RepositoryInterfaceHandle;
use bstr::BString;
use indexmap::IndexMap;
use shirabe_php_binding_macros::php_entity;
use shirabe_php_rpc::codec::DecodeError;
use shirabe_php_rpc::{FromRpcValue, PhpThrow, RpcValue, ToRpcValue as _, codec};

// The set holds the providers it was built from and the failures it met building it, so a
// plugin-built one is a complete instance.
php_entity! {
    handle: std::rc::Rc<FilterListProviderSet>,
    type_error: "a FilterListProviderSet",
    classes: {
        r"Composer\FilterList\FilterListProvider\FilterListProviderSet": {
            constructor: { handwritten: construct },
        },
    },
    methods: {
        r"Composer\FilterList\FilterListProvider\FilterListProviderSet": {
            handwritten: { module: self },
        },
    },
}

/// A `FilterListProviderInterface` of `$sources`: a UrlSourceFilterListProvider, or a repository
/// that is a filter list provider.
///
/// TODO(plugin): a FilterListProviderInterface implemented in PHP has no adapter on the Rust side,
/// so it cannot be passed here.
fn source(value: &RpcValue) -> Result<FilterListProvider, DecodeError> {
    if let Ok(EntityArg(provider)) =
        EntityArg::<std::rc::Rc<UrlSourceFilterListProvider>>::from_rpc_value(value)
    {
        return Ok(FilterListProvider::Source(provider));
    }
    if let Ok(repository) = RepositoryInterfaceHandle::from_rpc_arg(value)
        && repository.as_filter_list_provider().is_some()
    {
        return Ok(FilterListProvider::Repository(repository));
    }
    Err(codec::unexpected(
        "a FilterListProviderInterface the Rust side implements",
        value,
    ))
}

fn construct(call: &mut Call<'_>) -> Result<std::rc::Rc<FilterListProviderSet>, PhpThrow> {
    let repositories = decode_arg::<Vec<RepositoryInterfaceHandle>>(call, 0)?;
    let sources = call
        .arg::<Vec<RpcValue>>(1)?
        .iter()
        .map(source)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| call.arg_throw(1, error))?;
    let set = FilterListProviderSet::new(repositories, sources).map_err(call.failed())?;
    Ok(std::rc::Rc::new(set))
}

/// `getMatchingFilterLists()`, answering PHP's
/// `array{filter: array<string, array<FilterListEntry>>, unreachableRepos: array<string>}`.
fn get_matching_filter_lists(
    set: &std::rc::Rc<FilterListProviderSet>,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let packages = decode_arg::<Vec<PackageInterfaceHandle>>(call, 0)?;
    let configured_lists = call.arg::<Vec<BString>>(1)?;
    let ignore_unreachable = call.arg::<bool>(2)?;
    let matching = set
        .get_matching_filter_lists(&packages, &configured_lists, ignore_unreachable)
        .map_err(call.failed())?;
    Ok(RpcValue::Array(IndexMap::from([
        (
            BString::from("filter"),
            filter_lists_to_rpc_value(matching.filter),
        ),
        (
            BString::from("unreachableRepos"),
            matching.unreachable_repos.to_rpc_value(),
        ),
    ])))
}
