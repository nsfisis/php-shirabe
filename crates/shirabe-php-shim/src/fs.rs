use crate::{
    PhpResource, RuntimeException, StreamBacking, StreamState, UnexpectedValueException, bformat,
    path_from_bytes, path_to_bytes, php_str, utf8_text,
};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use std::io::{Read as _, Write as _};

pub const PHP_EOL: &BStr = php_str(b"\n");

pub const FILE_APPEND: i64 = 8;

pub const STDIN: PhpResource = PhpResource::Stdin;
pub const STDOUT: PhpResource = PhpResource::Stdout;
pub const STDERR: PhpResource = PhpResource::Stderr;

pub const PATHINFO_FILENAME: i64 = 64;
pub const PATHINFO_EXTENSION: i64 = 4;
pub const PATHINFO_DIRNAME: i64 = 1;
pub const PATHINFO_BASENAME: i64 = 2;

/// PHP `PHP_MAXPATHLEN`: the platform's `MAXPATHLEN` (`MAX_PATH` on Windows).
pub const PHP_MAXPATHLEN: i64 = if cfg!(windows) {
    260
} else if cfg!(target_os = "linux") {
    4096
} else {
    1024
};

pub const FILE_IGNORE_NEW_LINES: i64 = 2;

pub const SEEK_SET: i64 = 0;
pub const SEEK_CUR: i64 = 1;
pub const SEEK_END: i64 = 2;

pub const SKIP_DOTS: i64 = 4096;
pub const CHILD_FIRST: i64 = 16;
pub const SELF_FIRST: i64 = 0;

pub struct FilesystemIterator;

impl FilesystemIterator {
    pub const KEY_AS_PATHNAME: i64 = 256;
    pub const CURRENT_AS_FILEINFO: i64 = 0;
    pub const CURRENT_AS_PATHNAME: i64 = 32;
    pub const SKIP_DOTS: i64 = 4096;
}

/// PHP `new \FilesystemIterator($path, $flags)` flattened to the entries it yields: the direct
/// children of `path`, in readdir order, without descending into subdirectories.
pub fn filesystem_iterator(
    path: impl AsRef<std::path::Path>,
    flags: i64,
) -> Result<Vec<std::path::PathBuf>, UnexpectedValueException> {
    assert!(
        flags & FilesystemIterator::CURRENT_AS_PATHNAME != 0,
        "filesystem_iterator yields pathnames, so CURRENT_AS_PATHNAME must be set"
    );
    assert!(
        flags & FilesystemIterator::SKIP_DOTS != 0,
        "filesystem_iterator does not model the \".\" and \"..\" entries, so SKIP_DOTS must be set"
    );
    let base = path.as_ref();
    let rd = std::fs::read_dir(base).map_err(|_| {
        UnexpectedValueException::new(bformat!(
            "FilesystemIterator::__construct({base}): Failed to open directory"
        ))
    })?;
    Ok(rd.flatten().map(|entry| entry.path()).collect())
}

#[derive(Debug, Clone)]
pub struct DirectoryIteratorEntry {
    path: std::path::PathBuf,
}

impl DirectoryIteratorEntry {
    // SplFileInfo::getBasename(): the trailing name component.
    pub fn get_basename(&self) -> std::ffi::OsString {
        let path = self.path.as_os_str().as_encoded_bytes();
        let end = path
            .iter()
            .rposition(|&b| b != b'/' && b != b'\\')
            .map_or(0, |index| index + 1);
        let trimmed = &path[..end];
        let start = trimmed
            .iter()
            .rposition(|&b| b == b'/' || b == b'\\')
            .map_or(0, |index| index + 1);
        // SAFETY: the bytes come from an OsStr and are split only next to ASCII separators.
        unsafe { std::ffi::OsStr::from_encoded_bytes_unchecked(&trimmed[start..]) }.to_os_string()
    }
    // SplFileInfo::isFile() follows symlinks.
    pub fn is_file(&self) -> bool {
        std::fs::metadata(&self.path)
            .map(|m| m.is_file())
            .unwrap_or(false)
    }
    // SplFileInfo::getExtension(): substring after the basename's last '.'.
    pub fn get_extension(&self) -> std::ffi::OsString {
        let base = self.get_basename();
        let base = base.as_encoded_bytes();
        match base.iter().rposition(|&b| b == b'.') {
            // SAFETY: the bytes come from an OsStr and are split only next to an ASCII '.'.
            Some(index) => {
                unsafe { std::ffi::OsStr::from_encoded_bytes_unchecked(&base[index + 1..]) }
                    .to_os_string()
            }
            None => std::ffi::OsString::new(),
        }
    }
}

#[derive(Debug)]
pub struct RecursiveDirectoryIterator {
    root: std::path::PathBuf,
    flags: i64,
}

impl RecursiveDirectoryIterator {
    pub const SKIP_DOTS: i64 = 4096;
    pub const FOLLOW_SYMLINKS: i64 = 512;
}

#[derive(Debug)]
pub struct RecursiveIteratorIterator {
    entries: Vec<RecursiveIteratorFileInfo>,
    // Index of the entry the iteration is currently on, so get_sub_pathname() can report it.
    cursor: std::cell::Cell<usize>,
}

impl RecursiveIteratorIterator {
    pub const SELF_FIRST: i64 = 0;
    pub const CHILD_FIRST: i64 = 16;

    pub fn get_sub_pathname(&self) -> std::path::PathBuf {
        self.entries[self.cursor.get()].sub_pathname()
    }
}

pub struct RecursiveIteratorIter<'a> {
    inner: &'a RecursiveIteratorIterator,
    index: usize,
}

impl Iterator for RecursiveIteratorIter<'_> {
    type Item = RecursiveIteratorFileInfo;

    fn next(&mut self) -> Option<Self::Item> {
        if self.index < self.inner.entries.len() {
            // Publish the current position so get_sub_pathname() called inside the loop sees it.
            self.inner.cursor.set(self.index);
            let item = self.inner.entries[self.index].clone();
            self.index += 1;
            Some(item)
        } else {
            None
        }
    }
}

impl<'a> IntoIterator for &'a RecursiveIteratorIterator {
    type Item = RecursiveIteratorFileInfo;
    type IntoIter = RecursiveIteratorIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        RecursiveIteratorIter {
            inner: self,
            index: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RecursiveIteratorFileInfo {
    path: std::path::PathBuf,
    root: std::path::PathBuf,
}

impl RecursiveIteratorFileInfo {
    pub fn is_dir(&self) -> bool {
        // SplFileInfo::isDir() follows symlinks.
        std::fs::metadata(&self.path)
            .map(|m| m.is_dir())
            .unwrap_or(false)
    }

    pub fn is_file(&self) -> bool {
        std::fs::metadata(&self.path)
            .map(|m| m.is_file())
            .unwrap_or(false)
    }

    pub fn is_link(&self) -> bool {
        std::fs::symlink_metadata(&self.path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
    }

    pub fn get_pathname(&self) -> std::path::PathBuf {
        self.path.clone()
    }

    pub fn get_size(&self) -> anyhow::Result<i64> {
        match filesize(&self.path) {
            Some(size) => Ok(size),
            None => Err(RuntimeException::new(bformat!(
                "SplFileInfo::getSize(): stat failed for {}",
                self.path
            ))
            .into()),
        }
    }

    fn sub_pathname(&self) -> std::path::PathBuf {
        self.path
            .strip_prefix(&self.root)
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|_| self.get_pathname())
    }
}

pub fn recursive_directory_iterator(
    path: impl AsRef<std::path::Path>,
    flags: i64,
) -> Result<RecursiveDirectoryIterator, UnexpectedValueException> {
    let root = path.as_ref().to_path_buf();
    if !root.is_dir() {
        return Err(UnexpectedValueException::new(bformat!(
            "RecursiveDirectoryIterator::__construct({root}): Failed to open directory"
        )));
    }
    Ok(RecursiveDirectoryIterator { root, flags })
}

pub fn recursive_iterator_iterator(
    iter: RecursiveDirectoryIterator,
    mode: i64,
) -> RecursiveIteratorIterator {
    let mut entries = Vec::new();
    rii_walk(&iter.root, &iter.root, iter.flags, mode, &mut entries);
    RecursiveIteratorIterator {
        entries,
        cursor: std::cell::Cell::new(0),
    }
}

// Recursively collects directory entries in filesystem order, matching SplFileInfo recursion:
// real subdirectories are descended into (also symlinked dirs when FOLLOW_SYMLINKS is set), with the
// directory itself yielded before its children for SELF_FIRST and after them for CHILD_FIRST.
fn rii_walk(
    dir: &std::path::Path,
    root: &std::path::Path,
    flags: i64,
    mode: i64,
    out: &mut Vec<RecursiveIteratorFileInfo>,
) {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(_) => return,
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let is_real_dir = std::fs::symlink_metadata(&path)
            .map(|m| m.is_dir())
            .unwrap_or(false);
        let follows_symlink_dir = (flags & RecursiveDirectoryIterator::FOLLOW_SYMLINKS != 0)
            && std::fs::metadata(&path)
                .map(|m| m.is_dir())
                .unwrap_or(false);
        let info = RecursiveIteratorFileInfo {
            path: path.clone(),
            root: root.to_path_buf(),
        };
        if is_real_dir || follows_symlink_dir {
            if mode == RecursiveIteratorIterator::CHILD_FIRST {
                rii_walk(&path, root, flags, mode, out);
                out.push(info);
            } else {
                out.push(info);
                rii_walk(&path, root, flags, mode, out);
            }
        } else {
            out.push(info);
        }
    }
}

pub fn directory_iterator(
    path: impl AsRef<std::path::Path>,
) -> Result<Vec<DirectoryIteratorEntry>, UnexpectedValueException> {
    let base = path.as_ref();
    let rd = std::fs::read_dir(base).map_err(|_| {
        UnexpectedValueException::new(bformat!(
            "DirectoryIterator::__construct({base}): Failed to open directory"
        ))
    })?;
    // PHP's DirectoryIterator yields the "." and ".." entries before the real ones.
    let mut entries = vec![
        DirectoryIteratorEntry {
            path: base.join("."),
        },
        DirectoryIteratorEntry {
            path: base.join(".."),
        },
    ];
    for entry in rd.flatten() {
        entries.push(DirectoryIteratorEntry { path: entry.path() });
    }
    Ok(entries)
}

/// PHP `fopen()`. Returns a stream resource, or an error mirroring PHP's `false`-on-failure
/// (the I/O error carries the reason so callers that surface the warning text can use it).
pub fn fopen(
    file: impl AsRef<std::path::Path>,
    mode: impl AsRef<[u8]>,
) -> Result<PhpResource, std::io::Error> {
    let mode = BStr::new(mode.as_ref());
    let path = file.as_ref();
    let file = path_to_bytes(path);
    match file {
        b"php://output" | b"php://stdout" => return Ok(PhpResource::Stdout),
        b"php://stderr" => return Ok(PhpResource::Stderr),
        b"php://stdin" | b"php://input" => return Ok(PhpResource::Stdin),
        _ => {}
    }
    // Strip the binary/text flags PHP accepts as part of the mode.
    let base_mode: Vec<u8> = mode
        .iter()
        .copied()
        .filter(|c| *c != b'b' && *c != b't')
        .collect();
    let (readable, writable) = match base_mode.as_slice().as_bytes() {
        b"r" => (true, false),
        b"w" | b"a" | b"x" | b"c" => (false, true),
        _ => (true, true), // r+, w+, a+, x+, c+, rw, ...
    };
    // php://memory and php://temp are in-memory streams. PHP's memory wrapper ignores the read /
    // write restrictions implied by the mode: a memory stream opened with "w" is still readable
    // (this is what Symfony's ApplicationTester relies on -- it opens "php://memory" with "w" and
    // then rewinds + reads it back). So memory streams are always both readable and writable.
    if file == b"php://memory" || file.starts_with(b"php://temp") {
        return Ok(PhpResource::Stream(std::rc::Rc::new(
            std::cell::RefCell::new(StreamState::new(
                StreamBacking::Memory(std::io::Cursor::new(Vec::new())),
                true,
                true,
                BString::from(mode),
                BString::from(file),
            )),
        )));
    }
    let uri = BString::from(file);
    let mut options = std::fs::OpenOptions::new();
    match base_mode.as_slice() {
        b"r" => options.read(true),
        b"r+" => options.read(true).write(true),
        b"w" => options.write(true).create(true).truncate(true),
        b"w+" => options.read(true).write(true).create(true).truncate(true),
        b"a" => options.append(true).create(true),
        b"a+" => options.read(true).append(true).create(true),
        b"x" => options.write(true).create_new(true),
        b"x+" => options.read(true).write(true).create_new(true),
        // "c"/"c+": open or create without truncating, position at start.
        b"c" => options.write(true).create(true),
        b"c+" => options.read(true).write(true).create(true),
        _ => options.read(true),
    };
    let file = options.open(path)?;
    Ok(PhpResource::Stream(std::rc::Rc::new(
        std::cell::RefCell::new(StreamState::new(
            StreamBacking::File(file),
            readable,
            writable,
            BString::from(mode),
            uri,
        )),
    )))
}

/// PHP `fwrite()`. `length` caps the number of bytes written (`None` = whole string).
/// Returns the byte count written, or `None` for PHP's `false`-on-failure.
pub fn fwrite(stream: &PhpResource, data: impl AsRef<[u8]>, length: Option<i64>) -> Option<i64> {
    let bytes = data.as_ref();
    let bytes = match length {
        Some(l) if l >= 0 => &bytes[..(l as usize).min(bytes.len())],
        _ => bytes,
    };
    match stream {
        PhpResource::Stdin | PhpResource::Process(_) => None,
        PhpResource::Stdout => std::io::stdout()
            .write_all(bytes)
            .ok()
            .map(|_| bytes.len() as i64),
        PhpResource::Stderr => std::io::stderr()
            .write_all(bytes)
            .ok()
            .map(|_| bytes.len() as i64),
        PhpResource::Stream(state) => {
            let mut state = state.borrow_mut();
            if state.closed || !state.writable {
                return None;
            }
            let n = state.backing.as_rws().write(bytes).ok()?;
            Some(n as i64)
        }
    }
}

/// PHP `fread()`. Reads up to `length` bytes.
pub fn fread(stream: &PhpResource, length: i64) -> Option<Vec<u8>> {
    let cap = length.max(0) as usize;
    match stream {
        PhpResource::Stdin => {
            let mut buf = vec![0u8; cap];
            let n = std::io::stdin().read(&mut buf).ok()?;
            buf.truncate(n);
            Some(buf)
        }
        PhpResource::Stdout | PhpResource::Stderr | PhpResource::Process(_) => None,
        PhpResource::Stream(state) => {
            let mut state = state.borrow_mut();
            if state.closed || !state.readable {
                return None;
            }
            let mut buf = vec![0u8; cap];
            let n = match state.backing.as_rws().read(&mut buf) {
                Ok(n) => n,
                // A non-blocking stream with no data ready is not an error in PHP: fread() returns
                // the empty string and feof() stays false. std surfaces this as WouldBlock.
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Some(Vec::new()),
                Err(_) => return None,
            };
            if cap > 0 && n == 0 {
                state.eof = true;
            }
            buf.truncate(n);
            Some(buf)
        }
    }
}

/// PHP `feof()`: true only after a read has hit end-of-stream.
pub fn feof(stream: &PhpResource) -> bool {
    match stream {
        PhpResource::Stdin
        | PhpResource::Stdout
        | PhpResource::Stderr
        | PhpResource::Process(_) => false,
        PhpResource::Stream(state) => state.borrow().eof,
    }
}

/// PHP `fclose()`. Marks the stream closed; the backing is released when the last clone drops.
pub fn fclose(stream: &PhpResource) -> bool {
    match stream {
        PhpResource::Stdin | PhpResource::Stdout | PhpResource::Stderr => true,
        PhpResource::Process(_) => false,
        PhpResource::Stream(state) => {
            let mut state = state.borrow_mut();
            if state.closed {
                return false;
            }
            let _ = state.backing.as_rws().flush();
            state.closed = true;
            true
        }
    }
}

/// PHP `fgets()`. Reads one line, including the trailing newline, capped at `length-1` bytes
/// when given (matching PHP's `length` parameter).
pub fn fgets(stream: &PhpResource, length: Option<i64>) -> Option<BString> {
    let limit = match length {
        Some(l) if l > 0 => Some((l - 1) as usize),
        _ => None,
    };
    match stream {
        PhpResource::Stdin => {
            let stdin = std::io::stdin();
            let line = fgets_read_line(&mut stdin.lock(), limit).ok()?;
            if line.is_empty() {
                return None;
            }
            Some(line)
        }
        PhpResource::Stdout | PhpResource::Stderr | PhpResource::Process(_) => None,
        PhpResource::Stream(state) => {
            let mut state = state.borrow_mut();
            if state.closed || !state.readable {
                return None;
            }
            let line = fgets_read_line(state.backing.as_rws(), limit).ok()?;
            if line.is_empty() {
                state.eof = true;
                return None;
            }
            Some(line)
        }
    }
}

// Reads one byte at a time up to and including the next newline, stopping early at `limit` bytes.
fn fgets_read_line<R: std::io::Read + ?Sized>(
    r: &mut R,
    limit: Option<usize>,
) -> std::io::Result<BString> {
    let mut line = BString::default();
    let mut byte = [0u8; 1];
    loop {
        if let Some(max) = limit
            && line.len() >= max
        {
            break;
        }
        let n = r.read(&mut byte)?;
        if n == 0 {
            break;
        }
        line.push(byte[0]);
        if byte[0] == b'\n' {
            break;
        }
    }
    Ok(line)
}

/// PHP `fgetc()`: reads a single byte, or `None` at end-of-stream.
pub fn fgetc(stream: &PhpResource) -> Option<BString> {
    let mut byte = [0u8; 1];
    match stream {
        PhpResource::Stdin => {
            let n = std::io::stdin().read(&mut byte).ok()?;
            if n == 0 {
                return None;
            }
            Some(BString::from(&byte[..]))
        }
        PhpResource::Stdout | PhpResource::Stderr | PhpResource::Process(_) => None,
        PhpResource::Stream(state) => {
            let mut state = state.borrow_mut();
            if state.closed || !state.readable {
                return None;
            }
            let n = state.backing.as_rws().read(&mut byte).ok()?;
            if n == 0 {
                state.eof = true;
                return None;
            }
            Some(BString::from(&byte[..]))
        }
    }
}

/// PHP `ftell()`: the current position, or `None` for `false`-on-failure.
pub fn ftell(stream: &PhpResource) -> Option<i64> {
    match stream {
        PhpResource::Stdin
        | PhpResource::Stdout
        | PhpResource::Stderr
        | PhpResource::Process(_) => None,
        PhpResource::Stream(state) => {
            let mut state = state.borrow_mut();
            if state.closed {
                return None;
            }
            state
                .backing
                .as_rws()
                .stream_position()
                .ok()
                .map(|p| p as i64)
        }
    }
}

/// PHP `fseek()`. Returns 0 on success, -1 on failure.
pub fn fseek(stream: &PhpResource, offset: i64, whence: i64) -> i64 {
    let from = match whence {
        SEEK_CUR => std::io::SeekFrom::Current(offset),
        SEEK_END => std::io::SeekFrom::End(offset),
        _ => std::io::SeekFrom::Start(offset.max(0) as u64),
    };
    match stream {
        PhpResource::Stdin
        | PhpResource::Stdout
        | PhpResource::Stderr
        | PhpResource::Process(_) => -1,
        PhpResource::Stream(state) => {
            let mut state = state.borrow_mut();
            if state.closed {
                return -1;
            }
            match state.backing.as_rws().seek(from) {
                Ok(_) => {
                    state.eof = false;
                    0
                }
                Err(_) => -1,
            }
        }
    }
}

/// PHP `rewind()`: seek to the start.
pub fn rewind(stream: &PhpResource) -> bool {
    fseek(stream, 0, SEEK_SET) == 0
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileStat {
    pub dev: i64,
    pub ino: i64,
    pub mode: i64,
    pub nlink: i64,
    pub uid: i64,
    pub gid: i64,
    pub rdev: i64,
    pub size: i64,
    pub atime: i64,
    pub mtime: i64,
    pub ctime: i64,
    pub blksize: i64,
    pub blocks: i64,
}

impl FileStat {
    fn from_metadata(m: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt as _;
        Self {
            dev: m.dev() as i64,
            ino: m.ino() as i64,
            mode: m.mode() as i64,
            nlink: m.nlink() as i64,
            uid: m.uid() as i64,
            gid: m.gid() as i64,
            rdev: m.rdev() as i64,
            size: m.size() as i64,
            atime: m.atime(),
            mtime: m.mtime(),
            ctime: m.ctime(),
            blksize: m.blksize() as i64,
            blocks: m.blocks() as i64,
        }
    }
}

/// PHP `fstat()`: the stat of an open stream, or `None` on failure.
pub fn fstat(stream: &PhpResource) -> Option<FileStat> {
    use std::os::fd::AsFd as _;
    match stream {
        PhpResource::Stdin => fstat_fd(std::io::stdin().as_fd()),
        PhpResource::Stdout => fstat_fd(std::io::stdout().as_fd()),
        PhpResource::Stderr => fstat_fd(std::io::stderr().as_fd()),
        // A process handle is not a stream and has no descriptor of its own.
        PhpResource::Process(_) => None,
        PhpResource::Stream(state) => {
            let mut state = state.borrow_mut();
            if state.closed {
                return None;
            }
            match &mut state.backing {
                StreamBacking::File(f) => Some(FileStat::from_metadata(&f.metadata().ok()?)),
                // For in-memory streams only `size` is meaningful; the rest are reported as 0,
                // matching PHP fstat on php://temp.
                StreamBacking::Memory(c) => Some(FileStat {
                    size: c.get_ref().len() as i64,
                    ..FileStat::default()
                }),
                StreamBacking::Pipe(p) => {
                    use std::os::fd::AsRawFd as _;
                    // SAFETY: the pipe end is owned by the stream state, which is borrowed here.
                    fstat_fd(unsafe { std::os::fd::BorrowedFd::borrow_raw(p.as_raw_fd()) })
                }
            }
        }
    }
}

/// Stats an open descriptor with `fstat(2)`, used for the stdio streams and for pipes, neither of
/// which is backed by a `std::fs::File`.
fn fstat_fd(fd: std::os::fd::BorrowedFd<'_>) -> Option<FileStat> {
    let st = nix::sys::stat::fstat(fd).ok()?;
    Some(FileStat {
        dev: st.st_dev as i64,
        ino: st.st_ino as i64,
        mode: st.st_mode as i64,
        nlink: st.st_nlink as i64,
        uid: st.st_uid as i64,
        gid: st.st_gid as i64,
        rdev: st.st_rdev as i64,
        size: st.st_size as i64,
        atime: st.st_atime as i64,
        mtime: st.st_mtime as i64,
        ctime: st.st_ctime as i64,
        blksize: st.st_blksize as i64,
        blocks: st.st_blocks as i64,
    })
}

/// PHP `fflush()`.
pub fn fflush(stream: &PhpResource) -> bool {
    match stream {
        PhpResource::Stdin => true,
        PhpResource::Stdout => std::io::stdout().flush().is_ok(),
        PhpResource::Stderr => std::io::stderr().flush().is_ok(),
        PhpResource::Process(_) => false,
        PhpResource::Stream(state) => {
            let mut state = state.borrow_mut();
            if state.closed {
                return false;
            }
            state.backing.as_rws().flush().is_ok()
        }
    }
}

pub fn lstat(filename: impl AsRef<std::path::Path>) -> Option<FileStat> {
    Some(FileStat::from_metadata(
        &std::fs::symlink_metadata(filename).ok()?,
    ))
}

pub fn stat(filename: impl AsRef<std::path::Path>) -> Option<FileStat> {
    Some(FileStat::from_metadata(&std::fs::metadata(filename).ok()?))
}

/// PHP `chown($path, $user)` with a numeric user.
pub fn chown(path: impl AsRef<std::path::Path>, user: i64) -> bool {
    std::os::unix::fs::chown(path, Some(user as u32), None).is_ok()
}

/// PHP `chgrp($path, $group)` with a numeric group.
pub fn chgrp(path: impl AsRef<std::path::Path>, group: i64) -> bool {
    std::os::unix::fs::chown(path, None, Some(group as u32)).is_ok()
}

/// PHP `touch($path)`: creates the file when it is missing and stamps mtime/atime with the current
/// time. Returns `false` (PHP failure) on error.
pub fn touch(path: impl AsRef<std::path::Path>) -> bool {
    let path = path.as_ref();
    if !touch_create(path) {
        return false;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let now = nix::sys::time::TimeVal::new(
        now.as_secs() as nix::libc::time_t,
        now.subsec_micros() as nix::libc::suseconds_t,
    );
    nix::sys::stat::utimes(path, &now, &now).is_ok()
}

/// PHP's `touch` creates the file first if it does not exist. An existing path is never opened, so
/// directories — which `utimes` stamps just as well — go through untouched.
fn touch_create(path: &std::path::Path) -> bool {
    if path.exists() {
        return true;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .is_ok()
}

// PHP's `touch($path, $mtime, $atime)` passes whole seconds.
fn touch_impl(path: &std::path::Path, mtime: i64, atime: i64) -> bool {
    if !touch_create(path) {
        return false;
    }
    let atime = nix::sys::time::TimeVal::new(atime, 0);
    let mtime = nix::sys::time::TimeVal::new(mtime, 0);
    nix::sys::stat::utimes(path, &atime, &mtime).is_ok()
}

/// PHP `touch($path, $mtime)`: sets the modification time (and access time, per PHP, to the same
/// value). Returns `false` (PHP failure) on error.
pub fn touch_with_mtime(path: impl AsRef<std::path::Path>, mtime: i64) -> bool {
    touch_impl(path.as_ref(), mtime, mtime)
}

/// PHP `touch($path, $mtime, $atime)`.
pub fn touch_with_mtime_and_atime(
    path: impl AsRef<std::path::Path>,
    mtime: i64,
    atime: i64,
) -> bool {
    touch_impl(path.as_ref(), mtime, atime)
}

pub fn chmod(path: impl AsRef<std::path::Path>, mode: u32) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path.as_ref(), std::fs::Permissions::from_mode(mode)).is_ok()
}

pub fn fileperms(path: impl AsRef<std::path::Path>) -> Result<u32, std::io::Error> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(path.as_ref()).map(|m| m.mode())
}

pub fn filesize(path: impl AsRef<std::path::Path>) -> Option<i64> {
    std::fs::metadata(path).ok().map(|m| m.len() as i64)
}

pub fn file_exists(path: impl AsRef<std::path::Path>) -> bool {
    path.as_ref().exists()
}

pub fn is_writable(path: impl AsRef<std::path::Path>) -> bool {
    nix::unistd::access(path.as_ref(), nix::unistd::AccessFlags::W_OK).is_ok()
}

pub fn is_readable(path: impl AsRef<std::path::Path>) -> bool {
    let path = path.as_ref();
    match std::fs::metadata(path) {
        Ok(meta) => {
            if meta.is_dir() {
                std::fs::read_dir(path).is_ok()
            } else {
                std::fs::File::open(path).is_ok()
            }
        }
        Err(_) => false,
    }
}

pub fn is_executable(path: impl AsRef<std::path::Path>) -> bool {
    nix::unistd::access(path.as_ref(), nix::unistd::AccessFlags::X_OK).is_ok()
}

pub fn is_file(path: impl AsRef<std::path::Path>) -> bool {
    path.as_ref().is_file()
}

pub fn is_link(path: impl AsRef<std::path::Path>) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

pub fn is_dir(path: impl AsRef<std::path::Path>) -> bool {
    path.as_ref().is_dir()
}

/// PHP `readlink()`: the target the link points at, without resolving it further.
/// `None` is PHP's `false`-on-failure.
pub fn readlink(path: impl AsRef<std::path::Path>) -> Option<std::path::PathBuf> {
    std::fs::read_link(path).ok()
}

pub fn fileatime(filename: impl AsRef<std::path::Path>) -> Option<i64> {
    std::fs::metadata(filename.as_ref())
        .ok()
        .and_then(|m| m.accessed().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
}

pub fn filemtime(filename: impl AsRef<std::path::Path>) -> Option<i64> {
    std::fs::metadata(filename.as_ref())
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
}

pub fn unlink(path: impl AsRef<std::path::Path>) -> Result<(), std::io::Error> {
    std::fs::remove_file(path)?;
    clearstatcache_with_realpath_cache(true);
    Ok(())
}

pub fn file_put_contents(path: impl AsRef<std::path::Path>, data: impl AsRef<[u8]>) -> Option<i64> {
    let data = data.as_ref();
    std::fs::write(path, data).ok().map(|_| data.len() as i64)
}

/// Only `FILE_APPEND` is honored; `LOCK_EX` and `FILE_USE_INCLUDE_PATH` have no effect.
pub fn file_put_contents_with_flags(
    filename: impl AsRef<std::path::Path>,
    data: impl AsRef<[u8]>,
    flags: i64,
) -> Option<i64> {
    let data = data.as_ref();
    let append = flags & FILE_APPEND != 0;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true);
    if append {
        opts.append(true);
    } else {
        opts.truncate(true);
    }
    let mut file = opts.open(filename).ok()?;
    file.write_all(data).ok()?;
    Some(data.len() as i64)
}

pub fn file_get_contents(path: impl AsRef<std::path::Path>) -> std::io::Result<Vec<u8>> {
    let path = path.as_ref();
    // PHP supports the file:// stream wrapper; strip it to read the local file.
    let path = path_to_bytes(path)
        .strip_prefix(b"file://")
        .map_or(path, path_from_bytes);
    std::fs::read(path)
}

/// PHP `file_get_contents()` with an `$offset`.
pub fn file_get_contents_with_offset(
    path: impl AsRef<std::path::Path>,
    offset: u64,
) -> std::io::Result<Vec<u8>> {
    use std::io::{Read as _, Seek as _};
    let mut file = std::fs::File::open(path)?;
    file.seek(std::io::SeekFrom::Start(offset))?;
    let mut contents = Vec::new();
    file.read_to_end(&mut contents)?;
    Ok(contents)
}

pub fn file_get_contents_with_max_length(
    path: impl AsRef<std::path::Path>,
    length: usize,
) -> std::io::Result<Vec<u8>> {
    let path = path.as_ref();
    // PHP supports the file:// stream wrapper; strip it to read the local file.
    let path = path_to_bytes(path)
        .strip_prefix(b"file://")
        .map_or(path, path_from_bytes);
    let mut buf = Vec::new();
    std::fs::File::open(path)?
        .take(length as u64)
        .read_to_end(&mut buf)?;
    Ok(buf)
}

pub fn getcwd() -> Option<std::path::PathBuf> {
    std::env::current_dir().ok()
}

pub fn chdir(path: impl AsRef<std::path::Path>) -> anyhow::Result<()> {
    Ok(std::env::set_current_dir(path.as_ref())?)
}

pub fn glob(pattern: impl AsRef<[u8]>) -> Vec<BString> {
    glob_with_flags(pattern, 0)
}

pub const FILE_SKIP_EMPTY_LINES: i64 = 4;

pub fn file(filename: impl AsRef<std::path::Path>, flags: i64) -> Option<Vec<BString>> {
    let content = std::fs::read(filename).ok()?;
    let ignore_newlines = flags & FILE_IGNORE_NEW_LINES != 0;
    let skip_empty = flags & FILE_SKIP_EMPTY_LINES != 0;
    let mut lines = Vec::new();
    // PHP keeps the trailing newline on each element unless FILE_IGNORE_NEW_LINES is set.
    for line in content.split_inclusive(|&b| b == b'\n') {
        let mut l = BString::from(line);
        if ignore_newlines {
            if l.ends_with(b"\n") {
                l.pop();
            }
            if l.ends_with(b"\r") {
                l.pop();
            }
        }
        if skip_empty && l.is_empty() {
            continue;
        }
        lines.push(l);
    }
    Some(lines)
}

pub fn umask() -> u32 {
    // Linux exposes the current umask via /proc/self/status, which reads it without disturbing it.
    let from_proc = std::fs::read("/proc/self/status").ok().and_then(|status| {
        status.split(|b| *b == b'\n').find_map(|line| {
            let value = utf8_text(line.strip_prefix(b"Umask:")?)?;
            u32::from_str_radix(value.trim(), 8).ok()
        })
    });
    if let Some(mask) = from_proc {
        return mask;
    }
    // Elsewhere umask(2) is the only way to read it, and it is read-modify-write: set a value to
    // learn the previous one, then put that one back.
    let previous = nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o022));
    nix::sys::stat::umask(previous);
    previous.bits() as u32
}

pub fn mkdir(
    pathname: impl AsRef<std::path::Path>,
    mode: u32,
    recursive: bool,
) -> Result<(), std::io::Error> {
    use std::os::unix::fs::DirBuilderExt as _;
    // DirBuilder::mode passes the mode to mkdir(2), which applies the process umask, matching PHP.
    let mut builder = std::fs::DirBuilder::new();
    builder.mode(mode).recursive(recursive);
    builder.create(pathname.as_ref())
}

pub fn rmdir(dir: impl AsRef<std::path::Path>) -> Result<(), std::io::Error> {
    std::fs::remove_dir(dir)?;
    clearstatcache_with_realpath_cache(true);
    Ok(())
}

pub fn rename(
    old_name: impl AsRef<std::path::Path>,
    new_name: impl AsRef<std::path::Path>,
) -> Result<(), std::io::Error> {
    std::fs::rename(old_name, new_name)?;
    clearstatcache_with_realpath_cache(true);
    Ok(())
}

pub fn copy(
    source: impl AsRef<std::path::Path>,
    dest: impl AsRef<std::path::Path>,
) -> Result<(), std::io::Error> {
    std::fs::copy(source.as_ref(), dest.as_ref()).map(|_| ())
}

pub fn ftruncate(stream: &PhpResource, size: i64) -> bool {
    match stream {
        PhpResource::Stdin
        | PhpResource::Stdout
        | PhpResource::Stderr
        | PhpResource::Process(_) => false,
        PhpResource::Stream(state) => {
            let mut state = state.borrow_mut();
            if state.closed || !state.writable {
                return false;
            }
            let size = size.max(0) as u64;
            match &mut state.backing {
                StreamBacking::File(f) => f.set_len(size).is_ok(),
                StreamBacking::Memory(c) => {
                    // Grow or shrink the buffer; PHP ftruncate leaves the position unchanged.
                    let buf = c.get_mut();
                    buf.resize(size as usize, 0);
                    true
                }
                StreamBacking::Pipe(_) => false,
            }
        }
    }
}

pub fn symlink(
    target: impl AsRef<std::path::Path>,
    link: impl AsRef<std::path::Path>,
) -> Result<(), std::io::Error> {
    std::os::unix::fs::symlink(target.as_ref(), link.as_ref())
}

pub fn sys_get_temp_dir() -> std::path::PathBuf {
    std::env::temp_dir()
}

pub fn pathinfo(path: impl AsRef<[u8]>, option: i64) -> BString {
    let path = path.as_ref();
    match option {
        PATHINFO_DIRNAME => dirname(path),
        PATHINFO_BASENAME => basename(path),
        PATHINFO_EXTENSION => {
            let base = basename(path);
            match base.rfind_byte(b'.') {
                Some(index) => BString::from(&base[index + 1..]),
                None => BString::default(),
            }
        }
        PATHINFO_FILENAME => {
            let base = basename(path);
            match base.rfind_byte(b'.') {
                Some(index) => BString::from(&base[..index]),
                None => base,
            }
        }
        _ => unreachable!("pathinfo called with an unsupported single-component option"),
    }
}

/// The default of PHP's `realpath_cache_ttl`.
///
/// TODO(php-runtime): the `realpath_cache_ttl` and `realpath_cache_size` settings of the PHP
/// runtime are not consulted, and the size of the cache is not limited.
const REALPATH_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(120);

/// PHP's process-wide realpath cache: absolute paths, of directories and files alike, to what they
/// resolved to and when. Paths that do not resolve are not cached.
static REALPATH_CACHE: std::sync::LazyLock<
    std::sync::Mutex<IndexMap<std::ffi::OsString, (std::path::PathBuf, std::time::Instant)>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(IndexMap::new()));

/// PHP `realpath()`. As in PHP, what a path resolved to is remembered, together with every
/// directory leading to it, for `REALPATH_CACHE_TTL` or until `unlink()`, `rmdir()` or `rename()`
/// succeeds, so a path changed by another process may still resolve to its former target.
pub fn realpath(path: impl AsRef<std::path::Path>) -> Option<std::path::PathBuf> {
    let path = absolute_path(path.as_ref())?;
    // A trailing `/` or `/.` is looked up without it, and then requires a directory. Left in place,
    // it would make lstat(2) follow a symlink, which would pass for the directory it points to.
    let without_trailing_slash = path.components().as_path();
    let real_path = realpath_cached(
        without_trailing_slash,
        &mut REALPATH_CACHE.lock().unwrap(),
        std::time::Instant::now(),
    )?;
    if without_trailing_slash.as_os_str() != path.as_os_str()
        && std::fs::metadata(&real_path).is_ok_and(|metadata| !metadata.is_dir())
    {
        return None;
    }
    Some(real_path)
}

fn realpath_cached(
    path: &std::path::Path,
    cache: &mut IndexMap<std::ffi::OsString, (std::path::PathBuf, std::time::Instant)>,
    now: std::time::Instant,
) -> Option<std::path::PathBuf> {
    if let Some((real_path, cached_at)) = cache.get(path.as_os_str())
        && now.saturating_duration_since(*cached_at) < REALPATH_CACHE_TTL
    {
        return Some(real_path.clone());
    }

    let real_path = match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if !std::fs::symlink_metadata(path).ok()?.is_symlink() => {
            realpath_cached(parent, cache, now)?.join(name)
        }
        _ => {
            // realpath(3) of macOS drops `..` along with the name before it even if that name is
            // not a directory, which stat(2) rejects.
            std::fs::metadata(path).ok()?;
            path.canonicalize().ok()?
        }
    };
    cache.insert(path.as_os_str().to_owned(), (real_path.clone(), now));
    Some(real_path)
}

/// `path` with the working directory prepended if it is relative. An empty path is the working
/// directory itself.
fn absolute_path(path: &std::path::Path) -> Option<std::path::PathBuf> {
    if path.is_absolute() {
        Some(path.to_path_buf())
    } else if path.as_os_str().is_empty() {
        std::env::current_dir().ok()
    } else {
        Some(std::env::current_dir().ok()?.join(path))
    }
}

pub fn dirname(path: impl AsRef<[u8]>) -> BString {
    let path = path.as_ref();
    if path.is_empty() {
        return BString::default();
    }
    match path_from_bytes(path).parent() {
        // No parent: the root itself, or a path made up solely of slashes.
        None => BString::from("/"),
        // Path::parent yields an empty path where PHP's dirname returns ".".
        Some(parent) if parent.as_os_str().is_empty() => BString::from("."),
        Some(parent) => BString::from(path_to_bytes(parent)),
    }
}

pub fn basename(path: impl AsRef<[u8]>) -> BString {
    // PHP basename(): the trailing name component, after stripping trailing directory separators.
    let path = path.as_ref();
    let end = path
        .iter()
        .rposition(|&b| b != b'/' && b != b'\\')
        .map_or(0, |i| i + 1);
    let trimmed = &path[..end];
    match trimmed.iter().rposition(|&b| b == b'/' || b == b'\\') {
        Some(index) => BString::from(&trimmed[index + 1..]),
        None => BString::from(trimmed),
    }
}

pub fn basename_with_suffix(path: impl AsRef<[u8]>, suffix: impl AsRef<[u8]>) -> BString {
    let suffix = suffix.as_ref();
    let base = basename(path);
    // PHP strips the suffix only when it is a proper trailing part of the name,
    // never when it equals the whole basename.
    if base != suffix && base.ends_with(suffix) {
        BString::from(&base[..base.len() - suffix.len()])
    } else {
        base
    }
}

pub fn clearstatcache() {
    // Rust performs a fresh syscall for every metadata query; there is no stat
    // cache to invalidate.
}

/// PHP `clearstatcache($clear_realpath_cache)`: unlike `clearstatcache()`, it also empties the
/// realpath cache if told to.
pub fn clearstatcache_with_realpath_cache(clear_realpath_cache: bool) {
    // Rust performs a fresh syscall for every metadata query; there is no stat
    // cache to invalidate.
    if clear_realpath_cache {
        REALPATH_CACHE.lock().unwrap().clear();
    }
}

pub fn clearstatcache_with_realpath_cache_and_filename(
    clear_realpath_cache: bool,
    filename: impl AsRef<std::path::Path>,
) {
    // Rust performs a fresh syscall for every metadata query; there is no stat
    // cache to invalidate.
    if clear_realpath_cache && let Some(path) = absolute_path(filename.as_ref()) {
        REALPATH_CACHE.lock().unwrap().swap_remove(path.as_os_str());
    }
}

/// PHP `disk_free_space()`: the number of available bytes on the filesystem containing `directory`,
/// computed via `statvfs(3)` (`f_bavail * f_frsize`). Returns `None` (PHP `false`) on failure.
pub fn disk_free_space(directory: impl AsRef<std::path::Path>) -> Option<f64> {
    let stat = nix::sys::statvfs::statvfs(directory.as_ref()).ok()?;
    Some(stat.blocks_available() as f64 * stat.fragment_size() as f64)
}

pub const GLOB_MARK: i64 = 8;
pub const GLOB_ONLYDIR: i64 = 1024;
pub const GLOB_BRACE: i64 = 4096;

/// TODO(php-semantics): this approximates PHP's bundled glob (`main/php_glob.c`). It never
/// returns PHP's `false`, the `GLOB_*` values differ from PHP's, and `GLOB_NOSORT`,
/// `GLOB_NOCHECK`, `GLOB_NOESCAPE` and `GLOB_ERR` are not modeled. Brace alternatives are sorted
/// and deduplicated together instead of being kept in pattern order with duplicates, and an
/// unbalanced brace is not handled as PHP does. `[^...]` is taken as a negated class, which PHP
/// does not do. Backslash escapes, POSIX character classes (`[[:alpha:]]`), the `.` and `..`
/// entries matched by `.*`, and trailing or doubled slashes are not reproduced.
pub fn glob_with_flags(pattern: impl AsRef<[u8]>, flags: i64) -> Vec<BString> {
    let pattern = pattern.as_ref();
    let patterns = if flags & GLOB_BRACE != 0 {
        glob_expand_braces(pattern)
    } else {
        vec![BString::from(pattern)]
    };
    let mut results: Vec<BString> = Vec::new();
    for pattern in patterns {
        glob_collect(&pattern, flags, &mut results);
    }
    // PHP sorts the result set by default (GLOB_NOSORT is not modeled here).
    results.sort();
    results.dedup();
    results
}

fn glob_collect(pattern: &[u8], flags: i64, out: &mut Vec<BString>) {
    let (mut current, rest) = match pattern.strip_prefix(b"/") {
        Some(rest) => (vec![BString::from("/")], rest),
        None => (vec![BString::default()], pattern),
    };
    let segments: Vec<&[u8]> = rest.split(|&b| b == b'/').collect();
    for (idx, seg) in segments.iter().enumerate() {
        let is_last = idx == segments.len() - 1;
        let mut next: Vec<BString> = Vec::new();
        for base in &current {
            if seg.is_empty() {
                next.push(base.clone());
                continue;
            }
            if glob_has_wildcard(seg) {
                let read_base: &[u8] = if base.is_empty() { b"." } else { base };
                if let Ok(rd) = std::fs::read_dir(path_from_bytes(read_base)) {
                    for entry in rd.flatten() {
                        let name = entry.file_name();
                        let name = name.as_encoded_bytes();
                        if glob_fnmatch(seg, name) {
                            let path = glob_join(base, name);
                            if is_last || path_from_bytes(&path).is_dir() {
                                next.push(path);
                            }
                        }
                    }
                }
            } else {
                let path = glob_join(base, seg);
                let p = path_from_bytes(&path);
                if (is_last && p.exists()) || (!is_last && p.is_dir()) {
                    next.push(path);
                }
            }
        }
        current = next;
    }
    for mut path in current {
        let is_dir = path_from_bytes(&path).is_dir();
        if flags & GLOB_ONLYDIR != 0 && !is_dir {
            continue;
        }
        if flags & GLOB_MARK != 0 && is_dir && !path.ends_with(b"/") {
            path.push(b'/');
        }
        out.push(path);
    }
}

fn glob_join(base: &[u8], seg: &[u8]) -> BString {
    if base.is_empty() {
        BString::from(seg)
    } else if base == b"/" {
        bformat!("/{seg}")
    } else {
        bformat!("{base}/{seg}")
    }
}

fn glob_has_wildcard(seg: &[u8]) -> bool {
    seg.iter().any(|b| matches!(b, b'*' | b'?' | b'['))
}

fn glob_fnmatch(pattern: &[u8], name: &[u8]) -> bool {
    // A leading '.' is only matched by an explicit leading '.' in the pattern.
    if name.starts_with(b".") && !pattern.starts_with(b".") {
        return false;
    }
    glob_fnmatch_bytes(pattern, name)
}

fn glob_fnmatch_bytes(p: &[u8], s: &[u8]) -> bool {
    let mut pi = 0;
    let mut si = 0;
    let mut star: Option<usize> = None;
    let mut star_s = 0;
    while si < s.len() {
        if pi < p.len() {
            match p[pi] {
                b'*' => {
                    star = Some(pi);
                    star_s = si;
                    pi += 1;
                    continue;
                }
                b'?' => {
                    pi += 1;
                    si += 1;
                    continue;
                }
                b'[' => {
                    if let Some((matched, next_pi)) = glob_match_bracket(p, pi, s[si]) {
                        if matched {
                            pi = next_pi;
                            si += 1;
                            continue;
                        }
                    } else if p[pi] == s[si] {
                        // Unterminated '[' is treated as a literal.
                        pi += 1;
                        si += 1;
                        continue;
                    }
                }
                c => {
                    if c == s[si] {
                        pi += 1;
                        si += 1;
                        continue;
                    }
                }
            }
        }
        if let Some(sp) = star {
            pi = sp + 1;
            star_s += 1;
            si = star_s;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

// Returns (matched, index-after-']') for a `[...]` class, or None when the bracket is unterminated.
fn glob_match_bracket(p: &[u8], start: usize, c: u8) -> Option<(bool, usize)> {
    let mut i = start + 1;
    if i >= p.len() {
        return None;
    }
    let negate = p[i] == b'!' || p[i] == b'^';
    if negate {
        i += 1;
    }
    let mut matched = false;
    let mut first = true;
    while i < p.len() {
        if p[i] == b']' && !first {
            return Some((matched ^ negate, i + 1));
        }
        first = false;
        if i + 2 < p.len() && p[i + 1] == b'-' && p[i + 2] != b']' {
            if p[i] <= c && c <= p[i + 2] {
                matched = true;
            }
            i += 3;
        } else {
            if p[i] == c {
                matched = true;
            }
            i += 1;
        }
    }
    None
}

fn glob_expand_braces(pattern: &[u8]) -> Vec<BString> {
    let Some(open) = pattern.find_byte(b'{') else {
        return vec![BString::from(pattern)];
    };
    // Find the matching '}'.
    let mut depth = 0;
    let mut close = None;
    for (i, &b) in pattern.iter().enumerate().skip(open) {
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(close) = close else {
        return vec![BString::from(pattern)];
    };
    let prefix = &pattern[..open];
    let suffix = &pattern[close + 1..];
    let inner = &pattern[open + 1..close];
    let mut result = Vec::new();
    for alt in glob_split_top_commas(inner) {
        let combined = bformat!("{prefix}{alt}{suffix}");
        result.extend(glob_expand_braces(&combined));
    }
    result
}

fn glob_split_top_commas(inner: &[u8]) -> Vec<&[u8]> {
    let mut parts = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (i, &b) in inner.iter().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            b',' if depth == 0 => {
                parts.push(&inner[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&inner[start..]);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream_get_contents;

    // The expected values of the realpath() tests are what PHP 8.5 returns.
    #[test]
    #[serial_test::serial(realpath_cache)]
    fn realpath_resolves_like_php() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::create_dir_all(root.join("c/d")).unwrap();
        std::fs::write(root.join("a/f"), b"").unwrap();
        std::fs::write(root.join("c/x"), b"").unwrap();
        symlink(root.join("c/d"), root.join("a/l")).unwrap();
        symlink(root.join("nope"), root.join("dangling")).unwrap();

        // The second round is answered from the cache where the first one filled it.
        for _ in 0..2 {
            for (path, expected) in [
                ("a/f", Some("a/f")),
                ("a/l", Some("c/d")),
                ("a/l/", Some("c/d")),
                ("a/l/..", Some("c")),
                ("a/./b//", Some("a/b")),
                ("a/b/..", Some("a")),
                ("a//b", Some("a/b")),
                ("a/l/.", Some("c/d")),
                ("a/l/../x", Some("c/x")),
                ("a/l/../../a/l", Some("c/d")),
                ("a/f/", None),
                ("a/f/.", None),
                ("a/f/x", None),
                ("a/f/..", None),
                ("a/f/./x", None),
                ("a/f/../b", None),
                ("a/none/../b", None),
                ("dangling", None),
                ("a/none/..", None),
            ] {
                assert_eq!(
                    realpath(root.join(path)),
                    expected.map(|expected| root.join(expected)),
                    "{path}"
                );
            }
        }
        assert_eq!(
            realpath(""),
            std::env::current_dir().unwrap().canonicalize().ok()
        );
        assert_eq!(realpath("."), realpath(""));
    }

    #[test]
    #[serial_test::serial(realpath_cache)]
    fn realpath_cache_is_invalidated_like_php() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (dir, file, other) = (root.join("a"), root.join("a/f"), root.join("other"));
        std::fs::create_dir(&dir).unwrap();
        std::fs::create_dir(root.join("empty")).unwrap();
        // Fills the cache with a path that no longer exists.
        let cache_missing_file = || {
            std::fs::write(&file, b"").unwrap();
            assert!(realpath(&file).is_some());
            std::fs::remove_file(&file).unwrap();
            assert!(realpath(&file).is_some());
        };

        cache_missing_file();
        clearstatcache();
        assert!(unlink(&other).is_err());
        clearstatcache_with_realpath_cache_and_filename(false, &file);
        clearstatcache_with_realpath_cache_and_filename(true, &dir);
        clearstatcache_with_realpath_cache_and_filename(true, root.join("a//f"));
        assert!(realpath(&file).is_some());
        clearstatcache_with_realpath_cache_and_filename(true, &file);
        assert!(realpath(&file).is_none());

        cache_missing_file();
        std::fs::write(&other, b"").unwrap();
        rename(&other, root.join("renamed")).unwrap();
        assert!(realpath(&file).is_none());

        cache_missing_file();
        unlink(root.join("renamed")).unwrap();
        assert!(realpath(&file).is_none());

        cache_missing_file();
        rmdir(root.join("empty")).unwrap();
        assert!(realpath(&file).is_none());
    }

    #[test]
    fn reads_return_raw_bytes() {
        let stream = fopen("php://temp", "w+").unwrap();
        fwrite(&stream, b"\xff\xfe\n\xc3\xa9\x80", None);

        rewind(&stream);
        assert_eq!(
            fgets(&stream, None),
            Some(BString::from(b"\xff\xfe\n".as_slice()))
        );
        assert_eq!(fgetc(&stream), Some(BString::from(b"\xc3".as_slice())));
        assert_eq!(fread(&stream, 10), Some(b"\xa9\x80".to_vec()));

        rewind(&stream);
        assert_eq!(
            stream_get_contents(&stream),
            Some(b"\xff\xfe\n\xc3\xa9\x80".to_vec())
        );
    }

    #[test]
    fn memory_stream_round_trips() {
        let stream = fopen("php://temp", "w+").unwrap();

        assert_eq!(fwrite(&stream, "hello\n", None), Some(6));
        assert_eq!(fwrite(&stream, "world", None), Some(5));
        assert_eq!(ftell(&stream), Some(11));

        // Truncation past the end leaves the position untouched and reports the new size.
        assert!(rewind(&stream));
        assert_eq!(ftell(&stream), Some(0));
        assert!(!feof(&stream));

        // fgets reads up to and including the newline.
        assert_eq!(fgets(&stream, None), Some("hello\n".into()));
        // fread reads the requested number of bytes.
        assert_eq!(fread(&stream, 3).as_deref(), Some(&b"wor"[..]));
        assert_eq!(fgetc(&stream), Some("l".into()));
        assert_eq!(fread(&stream, 10).as_deref(), Some(&b"d"[..]));
        // A read past the end sets eof.
        assert_eq!(fread(&stream, 10).as_deref(), Some(&b""[..]));
        assert!(feof(&stream));

        // fstat reports the buffer size.
        let stat = fstat(&stream).unwrap();
        assert_eq!(stat.size, 11);

        // seek + truncate.
        assert_eq!(fseek(&stream, 5, SEEK_SET), 0);
        assert!(!feof(&stream)); // seek clears eof
        assert!(ftruncate(&stream, 5));
        assert_eq!(fstat(&stream).unwrap().size, 5);

        assert!(fclose(&stream));
    }

    #[test]
    fn fopen_missing_file_is_err() {
        assert!(fopen("/nonexistent/shirabe/test/path", "r").is_err());
    }

    #[test]
    fn directory_iterator_lists_entries() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("completion.bash"), b"").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();

        let entries = directory_iterator(dir.path()).unwrap();
        let basenames: Vec<std::ffi::OsString> = entries.iter().map(|e| e.get_basename()).collect();
        // PHP's DirectoryIterator includes the "." and ".." entries.
        assert!(basenames.contains(&".".into()));
        assert!(basenames.contains(&"..".into()));
        assert!(basenames.contains(&"completion.bash".into()));
        assert!(basenames.contains(&"sub".into()));

        let file = entries
            .iter()
            .find(|e| e.get_basename() == "completion.bash")
            .unwrap();
        assert!(file.is_file());
        assert_eq!(file.get_extension(), "bash");

        let sub = entries.iter().find(|e| e.get_basename() == "sub").unwrap();
        assert!(!sub.is_file());
    }

    #[test]
    fn directory_iterator_missing_dir_is_err() {
        assert!(directory_iterator("/nonexistent/shirabe/test/dir").is_err());
    }
}
