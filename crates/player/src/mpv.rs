//! The few parts of libmpv's C interface that the player needs. The library
//! is loaded at run time, so it can be replaced and isn't needed for building.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use libloading::Library;

const FORMAT_FLAG: c_int = 3;
const FORMAT_INT64: c_int = 4;
const FORMAT_DOUBLE: c_int = 5;
const FORMAT_NODE_MAP: c_int = 8;

/// What mpv answers when it has no option of that name.
const OPTION_NOT_FOUND: c_int = -5;

/// The scripts inside mpv, which "load-scripts" doesn't cover. The player needs
/// none of them, and they must stay off: LuaJIT runs code that it generates,
/// and macOS kills a program with the hardened runtime for that.
const BUILTIN_SCRIPTS: &[&str] = &[
    "osc",
    "load-stats-overlay",
    "load-console",
    "load-auto-profiles",
    "load-select",
    "load-positioning",
    "load-commands",
    "load-context-menu",
];

type Handle = *mut c_void;

#[repr(C)]
struct RawEvent {
    id: c_int,
    error: c_int,
    reply: u64,
    data: *mut c_void,
}

#[repr(C)]
struct RawProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct RawEndFile {
    reason: c_int,
    error: c_int,
    entry: i64,
    insert_id: i64,
    insert_count: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
union NodeValue {
    int: i64,
    list: *mut NodeList,
}

#[repr(C)]
struct Node {
    value: NodeValue,
    format: c_int,
}

#[repr(C)]
struct NodeList {
    count: c_int,
    values: *mut Node,
    keys: *mut *mut c_char,
}

struct Functions {
    error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    terminate_destroy: unsafe extern "C" fn(Handle),
    set_option_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    set_property_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    get_property_string: unsafe extern "C" fn(Handle, *const c_char) -> *mut c_char,
    free: unsafe extern "C" fn(*mut c_void),
    command_ret: unsafe extern "C" fn(Handle, *const *const c_char, *mut Node) -> c_int,
    free_node_contents: unsafe extern "C" fn(*mut Node),
    observe_property: unsafe extern "C" fn(Handle, u64, *const c_char, c_int) -> c_int,
    wait_event: unsafe extern "C" fn(Handle, f64) -> *mut RawEvent,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    /// An entry of mpv's playlist starts.
    Start(i64),
    End { reason: End, entry: i64 },
    Position(f64),
    Duration(f64),
    Pause(bool),
    /// Nothing left to play.
    Idle,
    /// The answer to a `script-message` command.
    Message,
    Shutdown,
    Other,
}

#[derive(Debug, PartialEq)]
pub enum End {
    Finished,
    Stopped,
    Failed(String),
}

pub struct Mpv {
    handle: Handle,
    f: Functions,
    _library: Library,
}

// SAFETY: libmpv's client functions may be called from any thread. Only
// `wait_event` must not run twice at once; the player calls it from one thread.
unsafe impl Send for Mpv {}
unsafe impl Sync for Mpv {}

#[cfg(windows)]
const NAMES: &[&str] = &["libmpv-2.dll"];
#[cfg(target_os = "macos")]
const NAMES: &[&str] = &["libmpv.2.dylib", "/opt/homebrew/lib/libmpv.2.dylib", "/usr/local/lib/libmpv.2.dylib"];
#[cfg(all(unix, not(target_os = "macos")))]
const NAMES: &[&str] = &["libmpv.so.2"];

/// Beside the program, in the Mac app's Frameworks folder, in the source tree's
/// vendor folder, or (except on Windows) wherever the system finds libraries.
fn candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().as_deref().and_then(|e| e.parent()) {
        for name in NAMES {
            out.push(dir.join(name));
            if cfg!(target_os = "macos") {
                out.push(dir.join("../Frameworks").join(name));
            }
            out.extend(dir.ancestors().skip(1).take(3).map(|d| d.join("vendor/mpv").join(name)));
        }
    }
    // Cargo puts test programs too deep in "target" for the search above.
    #[cfg(debug_assertions)]
    out.push(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../vendor/mpv")).join(NAMES[0]));
    out.retain(|p| p.exists());
    if cfg!(not(windows)) {
        out.extend(NAMES.iter().map(PathBuf::from));
    }
    out
}

#[cfg(unix)]
fn use_c_numbers() {
    // GTK changes the locale, and mpv refuses to start unless numbers use ".".
    unsafe extern "C" {
        fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
    }
    const LC_NUMERIC: c_int = if cfg!(target_os = "linux") { 1 } else { 4 };
    // SAFETY: a valid category and a constant, terminated string.
    unsafe { setlocale(LC_NUMERIC, c"C".as_ptr()) };
}

fn c(s: &str) -> Result<CString> {
    CString::new(s).context("text contains a zero byte")
}

impl Mpv {
    pub fn new(options: &[(&str, &str)]) -> Result<Self> {
        #[cfg(unix)]
        use_c_numbers();
        let mut library = Err(anyhow::anyhow!("libmpv was not found"));
        for (i, path) in candidates().iter().enumerate() {
            // SAFETY: loading libmpv has no preconditions.
            let result = unsafe { Library::new(path) }.with_context(|| format!("cannot load {}", path.display()));
            // If none loads, the first is the one that should have.
            if result.is_ok() || i == 0 {
                library = result;
            }
            if library.is_ok() {
                break;
            }
        }
        let library = library?;
        // SAFETY: the types above match mpv/client.h of client API version 2.
        let mpv = unsafe {
            macro_rules! get {
                ($name:literal) => {
                    *library.get(concat!("mpv_", $name, "\0").as_bytes())?
                };
            }
            let version: unsafe extern "C" fn() -> std::ffi::c_ulong = get!("client_api_version");
            if version() >> 16 != 2 {
                bail!("this version of libmpv is not supported");
            }
            let create: unsafe extern "C" fn() -> Handle = get!("create");
            let f = Functions {
                error_string: get!("error_string"),
                initialize: get!("initialize"),
                terminate_destroy: get!("terminate_destroy"),
                set_option_string: get!("set_option_string"),
                set_property_string: get!("set_property_string"),
                get_property_string: get!("get_property_string"),
                free: get!("free"),
                command_ret: get!("command_ret"),
                free_node_contents: get!("free_node_contents"),
                observe_property: get!("observe_property"),
                wait_event: get!("wait_event"),
            };
            let handle = create();
            if handle.is_null() {
                bail!("cannot start libmpv");
            }
            Mpv { handle, f, _library: library }
        };
        for name in BUILTIN_SCRIPTS {
            let n = c(name)?;
            // SAFETY: a live handle and terminated strings.
            let code = unsafe { (mpv.f.set_option_string)(mpv.handle, n.as_ptr(), c"no".as_ptr()) };
            // Which of them there are depends on the version of mpv.
            if code != OPTION_NOT_FOUND {
                mpv.check(code, name)?;
            }
        }
        for (name, value) in options {
            let (n, v) = (c(name)?, c(value)?);
            // SAFETY: a live handle and terminated strings, here and below.
            mpv.check(unsafe { (mpv.f.set_option_string)(mpv.handle, n.as_ptr(), v.as_ptr()) }, name)?;
        }
        mpv.check(unsafe { (mpv.f.initialize)(mpv.handle) }, "initialize")?;
        for (name, format) in [("time-pos", FORMAT_DOUBLE), ("duration", FORMAT_DOUBLE), ("pause", FORMAT_FLAG)] {
            let n = c(name)?;
            mpv.check(unsafe { (mpv.f.observe_property)(mpv.handle, 0, n.as_ptr(), format) }, name)?;
        }
        Ok(mpv)
    }

    fn error(&self, code: c_int) -> String {
        // SAFETY: mpv returns a constant string for every code.
        unsafe { CStr::from_ptr((self.f.error_string)(code)) }.to_string_lossy().into_owned()
    }

    fn check(&self, code: c_int, what: &str) -> Result<()> {
        if code < 0 {
            bail!("mpv: {what}: {}", self.error(code));
        }
        Ok(())
    }

    pub fn set(&self, name: &str, value: &str) -> Result<()> {
        let (n, v) = (c(name)?, c(value)?);
        self.check(unsafe { (self.f.set_property_string)(self.handle, n.as_ptr(), v.as_ptr()) }, name)
    }

    pub fn get(&self, name: &str) -> Option<String> {
        let n = c(name).ok()?;
        // SAFETY: a live handle and a terminated string; the result is null or
        // a string that is ours to free.
        unsafe {
            let p = (self.f.get_property_string)(self.handle, n.as_ptr());
            if p.is_null() {
                return None;
            }
            let value = CStr::from_ptr(p).to_string_lossy().into_owned();
            (self.f.free)(p.cast());
            Some(value)
        }
    }

    /// Runs a command. Returns the id of the playlist entry it added, if any.
    pub fn command(&self, args: &[&str]) -> Result<Option<i64>> {
        let strings = args.iter().map(|a| c(a)).collect::<Result<Vec<_>>>()?;
        let mut pointers: Vec<_> = strings.iter().map(|s| s.as_ptr()).collect();
        pointers.push(std::ptr::null());
        let mut node = Node { value: NodeValue { int: 0 }, format: 0 };
        // SAFETY: a null-terminated array of strings; mpv fills in the node,
        // whose format says which part of the union is valid.
        unsafe {
            self.check((self.f.command_ret)(self.handle, pointers.as_ptr(), &mut node), args[0])?;
            let mut entry = None;
            if node.format == FORMAT_NODE_MAP && !node.value.list.is_null() {
                let list = &*node.value.list;
                for i in 0..list.count as usize {
                    let value = &*list.values.add(i);
                    if CStr::from_ptr(*list.keys.add(i)) == c"playlist_entry_id" && value.format == FORMAT_INT64 {
                        entry = Some(value.value.int);
                    }
                }
            }
            (self.f.free_node_contents)(&mut node);
            Ok(entry)
        }
    }

    /// Waits for the next event. Must only be called from one thread.
    pub fn wait(&self, seconds: f64) -> Event {
        // SAFETY: the event and its data stay valid until the next call, and
        // the id and format say what the data points to.
        unsafe {
            let e = &*(self.f.wait_event)(self.handle, seconds);
            match e.id {
                1 => Event::Shutdown,
                6 => Event::Start(*(e.data as *const i64)),
                7 => {
                    let end = &*(e.data as *const RawEndFile);
                    let reason = match end.reason {
                        0 => End::Finished,
                        4 => End::Failed(self.error(end.error)),
                        _ => End::Stopped,
                    };
                    Event::End { reason, entry: end.entry }
                }
                11 => Event::Idle,
                16 => Event::Message,
                22 => {
                    let p = &*(e.data as *const RawProperty);
                    match (CStr::from_ptr(p.name).to_bytes(), p.format) {
                        (b"time-pos", FORMAT_DOUBLE) => Event::Position(*(p.data as *const f64)),
                        (b"duration", FORMAT_DOUBLE) => Event::Duration(*(p.data as *const f64)),
                        (b"pause", FORMAT_FLAG) => Event::Pause(*(p.data as *const c_int) != 0),
                        _ => Event::Other,
                    }
                }
                _ => Event::Other,
            }
        }
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        // SAFETY: nothing uses the handle after this.
        unsafe { (self.f.terminate_destroy)(self.handle) }
    }
}
