//! The methods a `Composer\IO\IOInterface` entity answers over RPC.

use crate::config::Config;
use crate::console::{Osc7501ProgramStatusEncoder, ProgramStatus};
use crate::io::{
    __php_binding_buffer_io, __php_binding_io_interface, BufferIO, ConsoleIO, IOInterface, LogLevel,
};
use crate::php_worker::call::PhpCall;
use crate::php_worker::rpc::entity::Call;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use messages::{write, write_error};
use shirabe_php_binding_macros::php_entity;
use shirabe_php_rpc::{PhpThrow, RpcValue, ToRpcValue as _};
use shirabe_php_shim::{
    JSON_INVALID_UTF8_IGNORE, JSON_UNESCAPED_SLASHES, JSON_UNESCAPED_UNICODE, PhpMixed, bformat,
    json_encode_ex, php_str,
};

// TODO(plugin): the remaining IOInterface surface (ask*, ...) is widened on demand. The ask*
// methods take `InputValue` defaults and validators, which cannot hold an int or float default, a
// non-string choice, or a validator returning any other PHP value.
php_entity! {
    handle: std::rc::Rc<dyn IOInterface>,
    type_error: "an IOInterface",
    class_of: |io| io.php_class().map(|class| class.as_bytes()).ok_or_else(|| {
        // TODO(plugin): only IO implementations with a generated proxy stub can cross the
        // boundary; the rest are an explicit error until stubs of their own are generated.
        PhpThrow::runtime("no proxy stub class is available for this IO implementation")
    }),
    classes: {
        r"Composer\IO\BaseIO": { ancestor: true },
        r"Composer\IO\ConsoleIO": { constructor: unimplemented },
        r"Composer\IO\NullIO": { constructor: unimplemented },
        r"Composer\IO\BufferIO": { constructor: { handwritten: construct_buffer_io } },
    },
    methods: {
        r"Composer\IO\IOInterface": {
            handwritten: {
                module: self,
                members: [
                    getAuthentication,
                    hasAuthentication,
                    loadConfiguration,
                    setAuthentication,
                    write,
                    writeError,
                ],
            },
            instance: {
                adapters: __php_binding_io_interface,
                target: dyn IOInterface,
                deref: |io| &**io,
            },
            unimplemented: [
                ask,
                askAndHideAnswer,
                askAndValidate,
                askConfirmation,
                overwrite,
                overwriteError,
                select,
                writeErrorRaw,
                writeRaw,
            ],
        },
        r"Composer\IO\BaseIO": {
            handwritten: {
                module: self,
                members: [
                    alert,
                    critical,
                    debug,
                    emergency,
                    error,
                    info,
                    log,
                    notice,
                    resetAuthentications,
                    warning,
                ],
            },
        },
        r"Composer\IO\ConsoleIO": {
            handwritten: {
                module: self,
                members: [
                    enableTimestamps,
                    isProgramStatusEnabled,
                    startProgramStatus,
                    writeOsc,
                    writeProgramStatus,
                    writeProgress,
                ],
            },
            unimplemented: [
                enableDebugging,
                getProgressBar,
                getTable,
            ],
        },
        r"Composer\IO\BufferIO": {
            instance: {
                adapters: __php_binding_buffer_io,
                target: BufferIO,
                deref: |io| {
                    io.as_any()
                        .downcast_ref::<BufferIO>()
                        .expect("only a BufferIO crosses as Composer\\IO\\BufferIO")
                },
            },
        },
    },
}

/// `write()` and `writeError()`, whose `$messages` is a string or a list of strings in PHP.
mod messages {
    use crate::io::IOInterface;
    use crate::php_worker::rpc::entity::Call;
    use bstr::{BString, ByteSlice as _};
    use shirabe_php_rpc::{PhpThrow, RpcValue};

    /// Decodes `($messages, bool $newline, int $verbosity)`.
    fn write_args(call: &Call<'_>) -> Result<(Vec<BString>, bool, i64), PhpThrow> {
        let messages = match call.args().first() {
            Some(RpcValue::String(_)) => vec![call.arg::<BString>(0)?],
            _ => call.arg::<Vec<BString>>(0)?,
        };
        Ok((messages, call.arg::<bool>(1)?, call.arg::<i64>(2)?))
    }

    pub(super) fn write(
        io: &std::rc::Rc<dyn IOInterface>,
        call: &mut Call<'_>,
    ) -> Result<RpcValue, PhpThrow> {
        let (messages, newline, verbosity) = write_args(call)?;
        for message in &messages {
            io.write_bytes(message.as_bstr(), newline, verbosity);
        }
        Ok(RpcValue::Null)
    }

    pub(super) fn write_error(
        io: &std::rc::Rc<dyn IOInterface>,
        call: &mut Call<'_>,
    ) -> Result<RpcValue, PhpThrow> {
        let (messages, newline, verbosity) = write_args(call)?;
        for message in &messages {
            io.write_error_bytes(message.as_bstr(), newline, verbosity);
        }
        Ok(RpcValue::Null)
    }
}

/// The PSR-3 methods of `BaseIO`, which all go through `log()`. The Rust side takes a context of
/// strings only, so the context is appended to the message here, the way `BaseIO::log()` does.
fn log_at(
    io: &std::rc::Rc<dyn IOInterface>,
    call: &Call<'_>,
    level: &BStr,
    first: usize,
) -> Result<RpcValue, PhpThrow> {
    let mut message = call.arg::<BString>(first)?;
    let context = call.arg::<PhpMixed>(first + 1)?;
    let empty = match &context {
        PhpMixed::Array(context) => context.is_empty(),
        PhpMixed::List(context) => context.is_empty(),
        _ => false,
    };
    if !empty
        && let Ok(json) = json_encode_ex(
            &context,
            JSON_INVALID_UTF8_IGNORE | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE,
        )
    {
        message = bformat!("{message} {json}");
    }
    io.as_base_io()
        .expect("every IO that crosses the boundary is a BaseIO")
        .log(level, message.as_bstr(), &[]);
    Ok(RpcValue::Null)
}

fn emergency(io: &std::rc::Rc<dyn IOInterface>, call: &mut Call<'_>) -> Result<RpcValue, PhpThrow> {
    log_at(io, call, LogLevel::EMERGENCY, 0)
}

fn alert(io: &std::rc::Rc<dyn IOInterface>, call: &mut Call<'_>) -> Result<RpcValue, PhpThrow> {
    log_at(io, call, LogLevel::ALERT, 0)
}

fn critical(io: &std::rc::Rc<dyn IOInterface>, call: &mut Call<'_>) -> Result<RpcValue, PhpThrow> {
    log_at(io, call, LogLevel::CRITICAL, 0)
}

fn error(io: &std::rc::Rc<dyn IOInterface>, call: &mut Call<'_>) -> Result<RpcValue, PhpThrow> {
    log_at(io, call, LogLevel::ERROR, 0)
}

fn warning(io: &std::rc::Rc<dyn IOInterface>, call: &mut Call<'_>) -> Result<RpcValue, PhpThrow> {
    log_at(io, call, LogLevel::WARNING, 0)
}

fn notice(io: &std::rc::Rc<dyn IOInterface>, call: &mut Call<'_>) -> Result<RpcValue, PhpThrow> {
    log_at(io, call, LogLevel::NOTICE, 0)
}

fn info(io: &std::rc::Rc<dyn IOInterface>, call: &mut Call<'_>) -> Result<RpcValue, PhpThrow> {
    log_at(io, call, LogLevel::INFO, 0)
}

fn debug(io: &std::rc::Rc<dyn IOInterface>, call: &mut Call<'_>) -> Result<RpcValue, PhpThrow> {
    log_at(io, call, LogLevel::DEBUG, 0)
}

fn log(io: &std::rc::Rc<dyn IOInterface>, call: &mut Call<'_>) -> Result<RpcValue, PhpThrow> {
    let level = call.arg::<BString>(0)?;
    log_at(io, call, level.as_bstr(), 1)
}

// `$repositoryName` is untyped in PHP; Composer passes a domain or a repository name, a string.
fn has_authentication(
    io: &std::rc::Rc<dyn IOInterface>,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let repository_name = call.arg::<BString>(0)?;
    Ok(io
        .has_authentication(repository_name.as_bstr())
        .to_rpc_value())
}

fn get_authentication(
    io: &std::rc::Rc<dyn IOInterface>,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let repository_name = call.arg::<BString>(0)?;
    Ok(io
        .get_authentication(repository_name.as_bstr())
        .to_rpc_value())
}

fn set_authentication(
    io: &std::rc::Rc<dyn IOInterface>,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    io.set_authentication(
        call.arg::<BString>(0)?,
        call.arg::<BString>(1)?,
        call.arg::<Option<BString>>(2)?,
    );
    Ok(RpcValue::Null)
}

fn reset_authentications(
    io: &std::rc::Rc<dyn IOInterface>,
    _: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    io.as_base_io()
        .expect("every IO that crosses the boundary is a BaseIO")
        .reset_authentications();
    Ok(RpcValue::Null)
}

/// The settings `BaseIO::loadConfiguration()` reads.
const LOADED_SETTINGS: [&BStr; 13] = [
    php_str(b"bitbucket-oauth"),
    php_str(b"github-oauth"),
    php_str(b"gitlab-oauth"),
    php_str(b"gitlab-token"),
    php_str(b"forgejo-token"),
    php_str(b"http-basic"),
    php_str(b"bearer"),
    php_str(b"custom-headers"),
    php_str(b"client-certificate"),
    php_str(b"github-domains"),
    php_str(b"gitlab-domains"),
    php_str(b"forgejo-domains"),
    php_str(b"process-timeout"),
];

/// The settings `BaseIO::loadConfiguration()` merges a domain into when an authentication names a
/// domain they do not list.
const IMPLICIT_DOMAIN_SETTINGS: [&BStr; 3] = [
    php_str(b"github-domains"),
    php_str(b"gitlab-domains"),
    php_str(b"forgejo-domains"),
];

/// `loadConfiguration()`. A Config plugin code constructed lives in the worker: the settings the
/// method reads are copied from it into a Config of the Rust side, which the method runs on, and
/// the domains it adds to that copy are merged back into the worker's Config under the same
/// source.
fn load_configuration(
    io: &std::rc::Rc<dyn IOInterface>,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let Some(RpcValue::PhpEntityHandle(handle)) = call.args().first() else {
        let config = call.entity::<std::rc::Rc<Config>>(0)?;
        io.load_configuration(&config).map_err(call.failed())?;
        return Ok(RpcValue::Null);
    };
    let handle = handle.clone();
    (|| -> anyhow::Result<()> {
        let mut settings = IndexMap::new();
        for key in LOADED_SETTINGS {
            let value: PhpMixed =
                PhpCall::Method(&handle, BStr::new("get")).run(vec![RpcValue::string(key)])?;
            settings.insert(BString::from(key), value);
        }
        let copy = Config::new(false, None);
        copy.merge(
            &IndexMap::from([(BString::from("config"), PhpMixed::Array(settings.clone()))]),
            "plugin",
        );
        io.load_configuration(&copy)?;
        for key in IMPLICIT_DOMAIN_SETTINGS {
            let domains = copy.get(key)?;
            if domains == settings[key] {
                continue;
            }
            let merged = IndexMap::from([(
                BString::from("config"),
                PhpMixed::Array(IndexMap::from([(BString::from(key), domains)])),
            )]);
            PhpCall::Method(&handle, BStr::new("merge")).run::<PhpMixed>(vec![
                PhpMixed::Array(merged).to_rpc_value(),
                RpcValue::string("implicit-due-to-auth"),
            ])?;
        }
        Ok(())
    })()
    .map_err(call.failed())?;
    Ok(RpcValue::Null)
}

fn console_io(io: &std::rc::Rc<dyn IOInterface>) -> &ConsoleIO {
    ConsoleIO::from_io(&**io)
        .expect("only a ConsoleIO or a BufferIO crosses as a Composer\\IO\\ConsoleIO")
}

fn is_program_status_enabled(
    io: &std::rc::Rc<dyn IOInterface>,
    _: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    Ok(console_io(io).is_program_status_enabled().to_rpc_value())
}

fn start_program_status(
    io: &std::rc::Rc<dyn IOInterface>,
    _: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    console_io(io).start_program_status();
    Ok(RpcValue::Null)
}

fn write_osc(io: &std::rc::Rc<dyn IOInterface>, call: &mut Call<'_>) -> Result<RpcValue, PhpThrow> {
    let command = call.arg::<BString>(0)?;
    let payload = call.arg::<BString>(1)?;
    console_io(io)
        .write_osc(command.as_bstr(), payload.as_bstr())
        .map_err(call.failed())?;
    Ok(RpcValue::Null)
}

/// `writeProgramStatus()`. The status is an object of the worker, from which what the encoders of
/// the Rust side read is copied.
fn write_program_status(
    io: &std::rc::Rc<dyn IOInterface>,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let Some(RpcValue::PhpEntityHandle(handle)) = call.args().first() else {
        return Err(PhpThrow::runtime(
            "Composer\\IO\\ConsoleIO::writeProgramStatus() expects a Composer\\Console\\ProgramStatus",
        ));
    };
    let handle = handle.clone();
    let status = (|| -> anyhow::Result<ProgramStatus> {
        let get = |method: &'static BStr| PhpCall::Method(&handle, method);
        let state: BString = get(BStr::new("getState")).run(vec![])?;
        let message: Option<BString> = get(BStr::new("getMessage")).run(vec![])?;
        let progress: Option<i64> = get(BStr::new("getProgress")).run(vec![])?;
        let mut status = ProgramStatus::new(state, message)?.with_progress(progress);
        let kind: RpcValue = get(BStr::new("getProtocolOption")).run(vec![
            RpcValue::string(Osc7501ProgramStatusEncoder::PROTOCOL),
            RpcValue::string("kind"),
        ])?;
        // The encoder ignores a kind that is not a string.
        if let RpcValue::String(kind) = kind {
            status = status.with_protocol_option(
                Osc7501ProgramStatusEncoder::PROTOCOL,
                "kind",
                PhpMixed::string(kind),
            );
        }
        Ok(status)
    })()
    .map_err(call.failed())?;
    console_io(io).write_program_status(status);
    Ok(RpcValue::Null)
}

fn write_progress(
    io: &std::rc::Rc<dyn IOInterface>,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    console_io(io).write_progress(call.arg::<Option<i64>>(0)?);
    Ok(RpcValue::Null)
}

/// `ConsoleIO::enableTimestamps()`, which a `BufferIO` inherits.
fn enable_timestamps(
    io: &std::rc::Rc<dyn IOInterface>,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let format = call.arg::<BString>(0)?;
    let console_io = console_io(io);
    console_io.enable_timestamps(Some(format.as_bstr()));
    Ok(RpcValue::Null)
}

// A BufferIO writes into a memory stream of its own and reads from its own string input, so a
// plugin-built one is a complete instance rather than a second view on the graph's IO.
fn construct_buffer_io(call: &mut Call<'_>) -> Result<std::rc::Rc<dyn IOInterface>, PhpThrow> {
    // TODO(plugin): an OutputFormatterInterface is a Symfony object the plugin builds in its
    // own process, and no proxy carries one to the Rust side.
    if !matches!(call.args().get(2), None | Some(RpcValue::Null)) {
        return Err(PhpThrow::runtime(
            "Shirabe does not support passing an output formatter to Composer\\IO\\BufferIO inside the plugin process yet",
        ));
    }
    let io =
        BufferIO::new(call.arg::<BString>(0)?, call.arg::<i64>(1)?, None).map_err(call.failed())?;
    Ok(std::rc::Rc::new(io))
}
