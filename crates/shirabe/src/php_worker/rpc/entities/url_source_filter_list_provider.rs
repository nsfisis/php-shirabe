//! The methods a `Composer\FilterList\FilterListProvider\UrlSourceFilterListProvider` entity
//! answers over RPC.

use crate::filter_list::filter_list_provider::UrlSourceFilterListProvider;
use crate::filter_list::source::UrlSource;
use crate::php_worker::codec::{constraint_from_rpc_value, filter_lists_to_rpc_value};
use crate::php_worker::rpc::entity::Call;
use crate::repository::FilterListProviderInterface;
use crate::util::HttpDownloader;
use bstr::BString;
use indexmap::IndexMap;
use shirabe_php_binding_macros::php_entity;
use shirabe_php_rpc::{PhpThrow, RpcValue, ToRpcValue as _};

// The provider holds nothing but the source it queries and the HttpDownloader it queries it
// with, so a plugin-built one is a complete instance.
php_entity! {
    handle: std::rc::Rc<UrlSourceFilterListProvider>,
    type_error: "a UrlSourceFilterListProvider",
    classes: {
        r"Composer\FilterList\FilterListProvider\UrlSourceFilterListProvider": {
            constructor: { handwritten: construct },
        },
    },
    methods: {
        r"Composer\Repository\FilterListProviderInterface": {
            handwritten: { module: self },
        },
    },
}

// TODO(plugin): an HttpDownloader plugin code constructed lives in the worker and is not an
// entity of the Rust side, so only the graph's HttpDownloader can be passed here.
fn construct(call: &mut Call<'_>) -> Result<std::rc::Rc<UrlSourceFilterListProvider>, PhpThrow> {
    let http_downloader = call.entity::<std::rc::Rc<HttpDownloader>>(0)?;
    let source = call.arg::<UrlSource>(1)?;
    Ok(std::rc::Rc::new(UrlSourceFilterListProvider::new(
        http_downloader,
        source,
    )))
}

fn has_filter(
    provider: &std::rc::Rc<UrlSourceFilterListProvider>,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    Ok(provider.has_filter().map_err(call.failed())?.to_rpc_value())
}

/// `getFilter()`, answering PHP's `array{filter: array<string, list<FilterListEntry>>}`.
fn get_filter(
    provider: &std::rc::Rc<UrlSourceFilterListProvider>,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let package_constraint_map = call
        .arg::<IndexMap<BString, RpcValue>>(0)?
        .into_iter()
        .map(|(package_name, constraint)| {
            Ok((package_name, constraint_from_rpc_value(&constraint)?))
        })
        .collect::<Result<IndexMap<_, _>, _>>()
        .map_err(|error| call.arg_throw(0, error))?;
    let configured_lists = call.arg::<Vec<BString>>(1)?;
    let filter = provider
        .get_filter(&package_constraint_map, &configured_lists)
        .map_err(call.failed())?;
    Ok(RpcValue::Array(IndexMap::from([(
        BString::from("filter"),
        filter_lists_to_rpc_value(filter),
    )])))
}

fn get_filter_lists(
    provider: &std::rc::Rc<UrlSourceFilterListProvider>,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    Ok(provider
        .get_filter_lists()
        .map_err(call.failed())?
        .to_rpc_value())
}
