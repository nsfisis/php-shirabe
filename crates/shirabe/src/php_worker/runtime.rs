//! The PHP runtime the ported code runs PHP code on in the worker.
//!
//! [`PhpRuntime`] stands for the worker set up to run Composer's PHP code, a plugin's or a script's:
//! the Composer PHP runtime (symfony/console, the Composer contracts) is loaded, and the autoloader
//! that resolves classes through the Rust-side [`ClassLoader`]s is on. Its methods set both up
//! before they run, once per worker session. The functions beside it run against whatever the
//! worker has loaded so far.
//!
//! [`ClassLoader`]: crate::autoload::ClassLoader

use crate::config::Config;
use crate::php_worker::call::PhpCall;
use crate::php_worker::{bundle, composer, context, error_handler, installed_versions};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_rpc::{FromRpcValue, PhpEntityHandle, RpcValue};
use shirabe_php_shim::{bformat, path_from_bytes};

/// The worker set up to run Composer's PHP code. `config` names the cache directory a runtime
/// bundle the worker cannot read in place is unpacked under.
#[derive(Debug, Clone)]
pub(crate) struct PhpRuntime {
    config: std::rc::Rc<Config>,
}

impl PhpRuntime {
    pub(crate) fn new(config: std::rc::Rc<Config>) -> Self {
        Self { config }
    }

    /// Loads the Composer PHP runtime and turns the script autoloader on, unless this session has
    /// already done so.
    fn prepare(&self) -> anyhow::Result<()> {
        load_composer_php_runtime(|| {
            let cache_dir = self.config.get_path("cache-dir")?;
            Ok(path_from_bytes(&cache_dir).to_path_buf())
        })?;
        ensure_script_autoloader()
    }

    /// Runs `call` on the prepared worker.
    pub(crate) fn run<R: FromRpcValue>(
        &self,
        call: PhpCall<'_>,
        args: Vec<RpcValue>,
    ) -> anyhow::Result<R> {
        self.prepare()?;
        call.run(args)
    }

    /// `class_exists($class, $autoload)`.
    pub(crate) fn class_exists(&self, class: &BStr, autoload: bool) -> anyhow::Result<bool> {
        self.run(
            PhpCall::Function(BStr::new("class_exists")),
            vec![RpcValue::string(class), RpcValue::Bool(autoload)],
        )
    }

    /// `is_a($class, $parent, true)`: whether the class named `class` is `parent` or extends or
    /// implements it.
    pub(crate) fn is_a_class(&self, class: &BStr, parent: &BStr) -> anyhow::Result<bool> {
        self.run(
            PhpCall::Function(BStr::new("is_a")),
            vec![
                RpcValue::string(class),
                RpcValue::string(parent),
                RpcValue::Bool(true),
            ],
        )
    }

    /// `is_subclass_of($class, $parent, true)`.
    pub(crate) fn is_subclass_of(&self, class: &BStr, parent: &BStr) -> anyhow::Result<bool> {
        self.run(
            PhpCall::Function(BStr::new("is_subclass_of")),
            vec![
                RpcValue::string(class),
                RpcValue::string(parent),
                RpcValue::Bool(true),
            ],
        )
    }

    /// `is_callable($callable)` for a `Class::method` string.
    pub(crate) fn is_callable(&self, callable: &BStr) -> anyhow::Result<bool> {
        self.run(
            PhpCall::Function(BStr::new("is_callable")),
            vec![RpcValue::string(callable)],
        )
    }

    /// `defined($name)`.
    pub(crate) fn defined(&self, name: &BStr) -> anyhow::Result<bool> {
        self.run(
            PhpCall::Function(BStr::new("defined")),
            vec![RpcValue::string(name)],
        )
    }

    /// `new $class(...$args)`, returning the PHP entity handle of the new entity.
    pub(crate) fn new_object(
        &self,
        class: &BStr,
        args: Vec<RpcValue>,
    ) -> anyhow::Result<PhpEntityHandle> {
        self.run(PhpCall::New(class), args)
    }

    /// `eval($code)`.
    pub(crate) fn eval(&self, code: BString) -> anyhow::Result<()> {
        self.run::<RpcValue>(
            PhpCall::Function(BStr::new("__shirabe_eval")),
            vec![RpcValue::string(code)],
        )?;
        Ok(())
    }

    /// `FilesystemRepository::primeInstalledVersionsForVendorDir($vendorDir)`.
    pub(crate) fn prime_installed_versions_for_vendor_dir(
        &self,
        vendor_dir: &BStr,
    ) -> anyhow::Result<()> {
        self.run::<RpcValue>(
            PhpCall::StaticMethod(
                BStr::new("Composer\\Repository\\FilesystemRepository"),
                BStr::new("primeInstalledVersionsForVendorDir"),
            ),
            vec![RpcValue::string(vendor_dir)],
        )?;
        Ok(())
    }

    /// `\Composer\Autoload\composerRequire($fileIdentifier, $file)`.
    pub(crate) fn composer_require(
        &self,
        file_identifier: &BStr,
        file: &BStr,
    ) -> anyhow::Result<()> {
        self.run::<RpcValue>(
            PhpCall::Function(BStr::new("__shirabe_composer_require")),
            vec![RpcValue::string(file_identifier), RpcValue::string(file)],
        )?;
        Ok(())
    }
}

/// Makes the worker's script-class autoloader active, unless this session has already done so,
/// so class queries in the child resolve classes through the Rust-side [`ClassLoader`]s
/// registered on the autoload stack.
///
/// [`ClassLoader`]: crate::autoload::ClassLoader
pub(crate) fn ensure_script_autoloader() -> anyhow::Result<()> {
    if context::with(|context| context.script_autoloader_enabled.get()) {
        return Ok(());
    }
    PhpCall::Function(BStr::new("__shirabe_enable_script_autoloader"))
        .run::<RpcValue>(Vec::new())?;
    context::with(|context| context.script_autoloader_enabled.set(true));
    Ok(())
}

/// Loads the Composer PHP runtime into the worker, unless this session has already done so, and
/// replays what was waiting for it: the `ErrorHandler::register()` calls and `installed.php`.
fn load_composer_php_runtime(
    cache_dir: impl FnOnce() -> anyhow::Result<std::path::PathBuf>,
) -> anyhow::Result<()> {
    if context::with(|context| context.composer_php_runtime_loaded.get()) {
        return Ok(());
    }
    let autoload = bformat!("{}/vendor/autoload.php", bundle::base_path(cache_dir)?);
    PhpCall::Function(BStr::new("__shirabe_require"))
        .run::<RpcValue>(vec![RpcValue::string(autoload)])?;
    context::with(|context| context.composer_php_runtime_loaded.set(true));
    error_handler::register_pending()?;
    composer::push_pending()?;
    installed_versions::load_pending()
}

/// For testing only: a test that never registers a plugin package still needs the Composer
/// PHP runtime in the worker before a class of its own can implement a Composer interface
/// there.
pub fn __ensure_composer_php_runtime(cache_dir: &std::path::Path) -> anyhow::Result<()> {
    load_composer_php_runtime(|| Ok(cache_dir.to_path_buf()))
}

/// `is_a($obj, $class)` evaluated in the worker: the child's own class table answers, so
/// parent classes are covered (a `PhpEntityHandle`'s `implements` lists interfaces only).
pub(crate) fn is_a(handle: &PhpEntityHandle, class: &BStr) -> anyhow::Result<bool> {
    PhpCall::Function(BStr::new("is_a")).run(vec![
        RpcValue::PhpEntityHandle(handle.clone()),
        RpcValue::string(class),
    ])
}

/// The replacement `doRenderThrowable` writes for an anonymous class name found in a message:
/// `(get_parent_class($class) ?: key(class_implements($class)) ?: 'class').'@anonymous'` when
/// `class_exists($class, false)`, else the name unchanged. Anonymous classes are declared only by
/// PHP code the worker ran, so the worker's class table answers, and without a worker no such
/// class exists.
pub(crate) fn anonymous_class_display_name(class: &BStr) -> anyhow::Result<BString> {
    let string = || RpcValue::string(class);
    let exists = shirabe_php_rpc::worker_is_running()
        && PhpCall::Function(BStr::new("class_exists"))
            .run::<bool>(vec![string(), RpcValue::Bool(false)])?;
    if !exists {
        return Ok(class.to_owned());
    }

    let get_parent_class = PhpCall::Function(BStr::new("get_parent_class"));
    let parent = match get_parent_class.run::<RpcValue>(vec![string()])? {
        RpcValue::Bool(false) => None,
        value => Some(
            BString::from_rpc_value(&value)
                .map_err(|error| get_parent_class.unsupported_shape(error))?,
        ),
    };
    let name = match parent {
        Some(parent) => parent,
        None => PhpCall::Function(BStr::new("class_implements"))
            .run::<IndexMap<BString, RpcValue>>(vec![string()])?
            .into_keys()
            .next()
            .unwrap_or_else(|| BString::from("class")),
    };
    Ok(bformat!("{name}@anonymous"))
}
