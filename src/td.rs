//! TDLib's JSON interface: one thread receives, anybody may ask.

use std::collections::HashMap;
use std::ffi::{c_char, c_double, c_int, CStr, CString};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::{json, Value};

use crate::os::{self, Library};

#[derive(Clone, Debug, PartialEq)]
pub struct TdError {
    pub code: i64,
    pub message: String,
}

impl std::fmt::Display for TdError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

pub type Answer = Result<Value, TdError>;
type Reply = Box<dyn FnOnce(Answer) + Send>;

pub struct Td {
    _lib: Library,
    client: c_int,
    send: unsafe extern "C" fn(c_int, *const c_char),
    pending: Mutex<HashMap<u64, Reply>>,
    next: AtomicU64,
    closed: AtomicBool,
}

impl Td {
    /// Loads TDLib and starts its receiving thread, which hands every update to `on_update`.
    pub fn start(natives: &Path, log: &Path, on_update: impl Fn(&Arc<Td>, Value) + Send + 'static) -> Result<Arc<Td>, String> {
        let lib = os::load_library(&natives.join(os::TDLIB))?;
        let loud = log::log_enabled!(log::Level::Debug);
        let missing = |e| format!("TDLib is not the version this app needs: {e}");
        unsafe {
            let create: unsafe extern "C" fn() -> c_int = *lib.get(b"td_create_client_id\0").map_err(missing)?;
            let send: unsafe extern "C" fn(c_int, *const c_char) = *lib.get(b"td_send\0").map_err(missing)?;
            let receive: unsafe extern "C" fn(c_double) -> *const c_char = *lib.get(b"td_receive\0").map_err(missing)?;
            let execute: unsafe extern "C" fn(*const c_char) -> *const c_char = *lib.get(b"td_execute\0").map_err(missing)?;
            for request in [
                json!({"@type": "setLogVerbosityLevel", "new_verbosity_level": if loud { 2 } else { 1 }}),
                // What became of each request, which TDLib tells nowhere else.
                json!({"@type": "setLogTagVerbosityLevel", "tag": "net_query", "new_verbosity_level": if loud { 4 } else { 1 }}),
                json!({"@type": "setLogTagVerbosityLevel", "tag": "file_loader", "new_verbosity_level": if loud { 4 } else { 1 }}),
                json!({"@type": "setLogStream", "log_stream": {"@type": "logStreamFile", "path": log.to_string_lossy(), "max_file_size": if loud { 50_000_000 } else { 2_000_000 }, "redirect_stderr": false}}),
            ] {
                execute(CString::new(request.to_string()).expect("no zero bytes").as_ptr());
            }
            let td = Arc::new(Td {
                _lib: lib,
                client: create(),
                send,
                pending: Default::default(),
                next: AtomicU64::new(1),
                closed: AtomicBool::new(false),
            });
            let me = td.clone();
            std::thread::Builder::new()
                .name("tdlib".into())
                .spawn(move || me.receive(receive, on_update))
                .map_err(|e| e.to_string())?;
            // The first request is what makes TDLib start talking.
            td.send(json!({"@type": "getOption", "name": "version"}));
            Ok(td)
        }
    }

    fn receive(self: &Arc<Td>, receive: unsafe extern "C" fn(c_double) -> *const c_char, on_update: impl Fn(&Arc<Td>, Value)) {
        loop {
            let p = unsafe { receive(1.0) };
            if p.is_null() {
                continue;
            }
            let Ok(mut v) = serde_json::from_slice::<Value>(unsafe { CStr::from_ptr(p) }.to_bytes()) else { continue };
            if let Some(id) = v.get("@extra").and_then(Value::as_u64) {
                let reply = self.pending.lock().remove(&id);
                if let Some(reply) = reply {
                    reply(answer(v));
                }
                continue;
            }
            let over = v["@type"] == "updateAuthorizationState" && v["authorization_state"]["@type"] == "authorizationStateClosed";
            if let Some(o) = v.as_object_mut() {
                o.remove("@client_id");
            }
            on_update(self, v);
            if over {
                self.closed.store(true, Ordering::Release);
                let left: Vec<Reply> = self.pending.lock().drain().map(|(_, r)| r).collect();
                for reply in left {
                    reply(Err(TdError { code: 500, message: "TDLib is closed".into() }));
                }
                return;
            }
        }
    }

    /// Asks and forgets the answer.
    pub fn send(&self, request: Value) {
        if let Ok(text) = CString::new(request.to_string()) {
            unsafe { (self.send)(self.client, text.as_ptr()) }
        }
    }

    /// Asks, and runs `reply` on TDLib's thread with the answer. It must not block there.
    pub fn then(&self, mut request: Value, reply: impl FnOnce(Answer) + Send + 'static) {
        if self.closed.load(Ordering::Acquire) {
            return reply(Err(TdError { code: 500, message: "TDLib is closed".into() }));
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        request["@extra"] = id.into();
        self.pending.lock().insert(id, Box::new(reply));
        self.send(request);
    }

    /// Asks and waits. Never from the UI or from TDLib's own thread.
    pub fn call(&self, request: Value, timeout: Duration) -> Answer {
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.then(request, move |a| {
            let _ = tx.send(a);
        });
        rx.recv_timeout(timeout).unwrap_or_else(|_| Err(TdError { code: 408, message: "Telegram did not answer in time".into() }))
    }
}

fn answer(v: Value) -> Answer {
    if v["@type"] == "error" {
        Err(TdError { code: v["code"].as_i64().unwrap_or(0), message: v["message"].as_str().unwrap_or("Unknown error").into() })
    } else {
        Ok(v)
    }
}

/// TDLib writes int64 as text and int53 as a number.
pub fn int(v: &Value) -> i64 {
    v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_come_as_text_or_as_numbers() {
        assert_eq!(int(&json!("-1001234567890123")), -1001234567890123);
        assert_eq!(int(&json!(42)), 42);
        assert_eq!(int(&json!(null)), 0);
        assert_eq!(int(&json!("garbage")), 0);
    }

    #[test]
    fn an_error_is_an_error() {
        let e = answer(json!({"@type": "error", "code": 404, "message": "Not Found"})).unwrap_err();
        assert_eq!((e.code, e.message.as_str()), (404, "Not Found"));
        assert!(answer(json!({"@type": "ok"})).is_ok());
    }
}
