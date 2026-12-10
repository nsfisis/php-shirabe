//! Porting rules for PHP environment variables: see `docs/dev/env-vars-porting.md`.

use crate::ValueError;

pub fn getenv_all() -> std::env::VarsOs {
    std::env::vars_os()
}

pub fn getenv<K: AsRef<std::ffi::OsStr>>(key: K) -> Option<std::ffi::OsString> {
    std::env::var_os(key)
}

/// PHP `putenv()`: `NAME=value` sets an environment variable and `NAME` unsets it. An empty
/// assignment or one starting with `=` is a `ValueError`.
///
/// PHP returns `false` when the C library fails to set the variable. [`std::env::set_var`] panics
/// in that case instead, so there is no `false` to return.
///
/// # Safety
///
/// Wraps [`std::env::set_var`] and [`std::env::remove_var`], which are unsafe: the caller must
/// ensure no other thread is concurrently reading or writing the process environment for the
/// duration of this call.
pub unsafe fn putenv(assignment: impl AsRef<std::ffi::OsStr>) -> anyhow::Result<()> {
    let assignment = assignment.as_ref().as_encoded_bytes();
    if assignment.is_empty() || assignment[0] == b'=' {
        return Err(ValueError::new(
            "putenv(): Argument #1 ($assignment) must have a valid syntax",
        )
        .into());
    }
    // PHP hands the assignment to the C library as a NUL-terminated string.
    let assignment = match assignment.iter().position(|&b| b == 0) {
        Some(nul) => &assignment[..nul],
        None => assignment,
    };
    // SAFETY: the assignment is split only at an ASCII `=` or NUL byte, so every part is still
    // valid encoded bytes of an `OsStr`.
    let os_str = |bytes| unsafe { std::ffi::OsStr::from_encoded_bytes_unchecked(bytes) };
    match assignment.iter().position(|&b| b == b'=') {
        Some(eq) => {
            let (key, value) = (os_str(&assignment[..eq]), os_str(&assignment[eq + 1..]));
            record(EnvStorageKind::Process, key, Some(value));
            unsafe { std::env::set_var(key, value) }
        }
        // unsetenv("") fails with EINVAL, which PHP ignores.
        None if assignment.is_empty() => {}
        None => {
            let name = os_str(assignment);
            record(EnvStorageKind::Process, name, None);
            unsafe { std::env::remove_var(name) }
        }
    }
    Ok(())
}

/// Which of the three environment storages a recorded mutation writes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvStorageKind {
    /// The real process environment, as `putenv()` writes it.
    Process,
    /// The `$_ENV` superglobal.
    Env,
    /// The `$_SERVER` superglobal.
    Server,
}

/// One recorded write. `value` is `None` for an unset.
#[derive(Debug, Clone)]
pub struct EnvMutation {
    pub storage: EnvStorageKind,
    pub key: std::ffi::OsString,
    pub value: Option<std::ffi::OsString>,
}

static ENV_MUTATIONS: std::sync::Mutex<Vec<EnvMutation>> = std::sync::Mutex::new(Vec::new());

fn record(storage: EnvStorageKind, key: &std::ffi::OsStr, value: Option<&std::ffi::OsStr>) {
    ENV_MUTATIONS.lock().unwrap().push(EnvMutation {
        storage,
        key: key.to_os_string(),
        value: value.map(|value| value.to_os_string()),
    });
}

/// The mutations recorded after the first `cursor` ones, and the cursor that follows them.
///
/// A separate PHP runtime holds the environment it was handed when it started; replaying these
/// writes in order is what brings its three storages back in line with this process's.
pub fn env_mutations_since(cursor: usize) -> (usize, Vec<EnvMutation>) {
    let mutations = ENV_MUTATIONS.lock().unwrap();
    (mutations.len(), mutations[cursor..].to_vec())
}

/// Applies, in order, the writes a separate PHP runtime made to its own environment storages, and
/// records them like any other write, so a third runtime is told about them as well. Answers the
/// positions they take in the record: the runtime that made them has no need to be told.
///
/// # Panics
///
/// If a write to the process environment names a variable `putenv()` cannot set.
///
/// # Safety
///
/// The same as for [`putenv`].
pub unsafe fn apply_env_mutations(mutations: Vec<EnvMutation>) -> std::ops::Range<usize> {
    for mutation in &mutations {
        let key = &mutation.key;
        match mutation.storage {
            EnvStorageKind::Process => match &mutation.value {
                Some(value) => unsafe { std::env::set_var(key, value) },
                None => unsafe { std::env::remove_var(key) },
            },
            EnvStorageKind::Env => PHP_ENV.lock().unwrap().apply(key, mutation.value.as_ref()),
            EnvStorageKind::Server => PHP_SERVER
                .lock()
                .unwrap()
                .0
                .apply(key, mutation.value.as_ref()),
        }
    }
    let mut recorded = ENV_MUTATIONS.lock().unwrap();
    let start = recorded.len();
    recorded.extend(mutations);
    start..recorded.len()
}

pub struct Superglobal {
    storage: EnvStorageKind,
    vars: indexmap::IndexMap<std::ffi::OsString, std::ffi::OsString>,
}

pub struct SuperglobalServer(Superglobal);

impl Superglobal {
    fn from_env_vars(storage: EnvStorageKind) -> Self {
        let vars = std::env::vars_os().collect();
        Self { storage, vars }
    }

    pub fn get_all(&self) -> impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)> + '_ {
        self.vars.iter().map(|(k, v)| (k.clone(), v.clone()))
    }

    pub fn get<K: AsRef<std::ffi::OsStr>>(&self, key: K) -> Option<std::ffi::OsString> {
        self.vars.get(key.as_ref()).cloned()
    }

    pub fn put(&mut self, key: std::ffi::OsString, value: std::ffi::OsString) {
        record(self.storage, &key, Some(&value));
        self.vars.insert(key, value);
    }

    pub fn clear<K: AsRef<std::ffi::OsStr>>(&mut self, key: K) {
        record(self.storage, key.as_ref(), None);
        self.vars.shift_remove(key.as_ref());
    }

    fn apply(&mut self, key: &std::ffi::OsStr, value: Option<&std::ffi::OsString>) {
        match value {
            Some(value) => {
                self.vars.insert(key.to_os_string(), value.clone());
            }
            None => {
                self.vars.shift_remove(key);
            }
        }
    }
}

impl SuperglobalServer {
    fn from_env_vars() -> Self {
        Self(Superglobal::from_env_vars(EnvStorageKind::Server))
    }

    pub fn get_all(&self) -> impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)> + '_ {
        self.0.get_all()
    }

    pub fn get<K: AsRef<std::ffi::OsStr>>(&self, key: K) -> Option<std::ffi::OsString> {
        self.0.get(key)
    }

    pub fn put(&mut self, key: std::ffi::OsString, value: std::ffi::OsString) {
        self.0.put(key, value)
    }

    pub fn clear<K: AsRef<std::ffi::OsStr>>(&mut self, key: K) {
        self.0.clear(key)
    }

    pub fn argv(&self) -> std::env::ArgsOs {
        std::env::args_os()
    }

    pub fn php_self(&self) -> Option<std::ffi::OsString> {
        self.argv().next()
    }
}

/// PHP superglobal $_SERVER. $_SERVER is a snapshot at startup. Modifying it does not affect the
/// real environment variables, while putenv() does.
pub static PHP_SERVER: std::sync::LazyLock<std::sync::Mutex<SuperglobalServer>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(SuperglobalServer::from_env_vars()));

/// PHP superglobal $_ENV. $_ENV is a snapshot at startup. Modifying it does not affect the real
/// environment variables, while putenv() does.
pub static PHP_ENV: std::sync::LazyLock<std::sync::Mutex<Superglobal>> =
    std::sync::LazyLock::new(|| {
        std::sync::Mutex::new(Superglobal::from_env_vars(EnvStorageKind::Env))
    });
