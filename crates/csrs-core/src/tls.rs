//! Makes csrs.so itself unloadable.
//!
//! libstd registers thread-local destructors through
//! `__cxa_thread_atexit_impl`; glibc then refuses to unmap the library until
//! the registering thread exits. The game thread only exits at process exit,
//! by which time the engine (tier0 allocator, Metamod's KHook) is gone, and
//! running our destructors (C++ statics, TLS) then crashes the process.
//! These definitions are linked into csrs.so as local symbols, so libstd's
//! references bind here: game-thread destructors are recorded and run in
//! `rs_on_unload`, and pthread keys we created are deleted, so Metamod's
//! dlclose really unmaps the library while everything is still alive.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering};

type Dtor = unsafe extern "C" fn(*mut u8);

struct Entry(Dtor, *mut u8);
unsafe impl Send for Entry {}

static GAME_THREAD: AtomicU64 = AtomicU64::new(0);
static DTORS: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
static KEYS: Mutex<Vec<libc::pthread_key_t>> = Mutex::new(Vec::new());

pub fn set_game_thread() {
    GAME_THREAD.store(unsafe { libc::pthread_self() } as u64, Ordering::Relaxed);
}

pub fn on_game_thread() -> bool {
    unsafe { libc::pthread_self() as u64 == GAME_THREAD.load(Ordering::Relaxed) }
}

fn real(name: &std::ffi::CStr, cache: &AtomicPtr<c_void>) -> *mut c_void {
    let mut f = cache.load(Ordering::Relaxed);
    if f.is_null() {
        f = unsafe { libc::dlsym(libc::RTLD_NEXT, name.as_ptr()) };
        cache.store(f, Ordering::Relaxed);
    }
    f
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __cxa_thread_atexit_impl(dtor: Dtor, obj: *mut u8, dso: *mut u8) -> i32 {
    if on_game_thread() {
        DTORS.lock().unwrap_or_else(|p| p.into_inner()).push(Entry(dtor, obj));
        return 0;
    }
    static REAL: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    let f = real(c"__cxa_thread_atexit_impl", &REAL);
    if f.is_null() {
        return 0;
    }
    let f: unsafe extern "C" fn(Dtor, *mut u8, *mut u8) -> i32 = unsafe { std::mem::transmute(f) };
    unsafe { f(dtor, obj, dso) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pthread_key_create(key: *mut libc::pthread_key_t, dtor: Option<unsafe extern "C" fn(*mut c_void)>) -> i32 {
    static REAL: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    let f = real(c"pthread_key_create", &REAL);
    if f.is_null() {
        return libc::EAGAIN;
    }
    let f: unsafe extern "C" fn(*mut libc::pthread_key_t, Option<unsafe extern "C" fn(*mut c_void)>) -> i32 = unsafe { std::mem::transmute(f) };
    let rc = unsafe { f(key, dtor) };
    if rc == 0 {
        KEYS.lock().unwrap_or_else(|p| p.into_inner()).push(unsafe { *key });
    }
    rc
}

/// Runs recorded game-thread TLS destructors and deletes our pthread keys.
/// Must be the last thing csrs does before Metamod unloads it.
pub fn release() {
    loop {
        let next = DTORS.lock().unwrap_or_else(|p| p.into_inner()).pop();
        match next {
            Some(Entry(f, obj)) => unsafe { f(obj) },
            None => break,
        }
    }
    let keys: Vec<_> = std::mem::take(&mut *KEYS.lock().unwrap_or_else(|p| p.into_inner()));
    for k in keys {
        unsafe { libc::pthread_key_delete(k) };
    }
}
