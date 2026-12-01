//! The host borrows arguments and takes ownership of returned buffers.
use super::*;
use std::{
    cell::{Cell, RefCell},
    ptr, slice,
    task::{Context as Task, Poll, Waker},
};

#[link(wasm_import_module = "atoms")]
unsafe extern "C" {
    #[link_name = "sync"]
    fn host_sync(ptr: u32, len: u32) -> u64;
    #[link_name = "transaction"]
    fn host_transaction(token: u32) -> i32;
}

thread_local! {
    static TURN: RefCell<Option<Turn>> = const { RefCell::new(None) };
    static TRANSACTION: Cell<*mut ()> = const { Cell::new(ptr::null_mut()) };
    static ENTERED: Cell<bool> = const { Cell::new(false) };
}

struct Turn {
    requests: Rc<pending::Requests>,
    future: Operation<'static>,
}

struct Thunk<'a> {
    callback: &'a mut dyn FnMut() -> Result<()>,
    result: Option<Result<()>>,
}

#[unsafe(no_mangle)]
pub extern "C" fn atoms_abi() -> u32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn atoms_alloc(len: u32) -> u32 {
    Box::into_raw(vec![0u8; len as usize].into_boxed_slice()) as *mut u8 as u32
}

/// # Safety
/// The pair must name a live allocation returned from this module of exactly this size.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn atoms_free(ptr: u32, len: u32) {
    if len == 0 {
        return;
    }
    drop(unsafe { Box::from_raw(ptr::slice_from_raw_parts_mut(ptr as *mut u8, len as usize)) });
}

fn output(value: Value) -> u64 {
    let bytes = serde_json::to_vec(&value).unwrap().into_boxed_slice();
    let len = bytes.len() as u64;
    let ptr = Box::into_raw(bytes) as *mut u8 as u32;
    (u64::from(ptr) << 32) | len
}

unsafe fn input(ptr: u32, len: u32) -> Value {
    let bytes = unsafe { slice::from_raw_parts(ptr as *const u8, len as usize) };
    serde_json::from_slice(bytes).expect("host sent invalid JSON")
}

fn checked(value: Value) -> Result<Value> {
    if value["ok"] == true {
        return Ok(value);
    }
    Err(serde_json::from_value(value["error"].clone())
        .unwrap_or_else(|_| Error::new("internal", "Malformed host reply")))
}

struct WasmHost(Rc<pending::Requests>);
impl Host for WasmHost {
    fn sync(&self, message: Value) -> Result<Value> {
        let bytes = serde_json::to_vec(&message).map_err(|e| Error::domain(e.to_string()))?;
        let packed = unsafe { host_sync(bytes.as_ptr() as u32, bytes.len() as u32) };
        let (ptr, len) = ((packed >> 32) as u32, packed as u32);
        let reply = unsafe { input(ptr, len) };
        unsafe { atoms_free(ptr, len) };
        checked(reply)
    }

    fn transaction(&self, callback: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        let mut thunk = Thunk {
            callback,
            result: None,
        };
        let pointer = ptr::from_mut(&mut thunk);
        // The host re-enters tx_run synchronously while this stack frame is
        // live. Keep the slot occupied throughout customer code to reject
        // nested transactions before handing another token to the host.
        if !TRANSACTION.get().is_null() {
            return Err(Error::new("tx_state", "Nested transaction"));
        }
        ENTERED.set(false);
        TRANSACTION.set(pointer.cast());
        let status = unsafe { host_transaction(pointer as u32) };
        TRANSACTION.set(ptr::null_mut());
        match (status, thunk.result) {
            (1, Some(Ok(()))) => Ok(()),
            (_, Some(Err(error))) => Err(error),
            _ => Err(Error::new("tx_state", "Storage rejected the transaction")),
        }
    }

    fn request(&self, message: Value) -> Operation<'_> {
        Box::pin(async move {
            if !TRANSACTION.get().is_null() {
                return Err(Error::new(
                    "tx_state",
                    "Cannot await a host operation in a transaction",
                ));
            }
            checked(self.0.request(message).await)
        })
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn tx_run(token: u32) -> u32 {
    let pointer = TRANSACTION.get();
    assert!(
        !pointer.is_null() && pointer as u32 == token && !ENTERED.replace(true),
        "invalid transaction token"
    );
    // Host code holds only the integer token. No Rust reference to the
    // thunk is live across this call, and ENTERED prevents duplicate access.
    let thunk = unsafe { &mut *pointer.cast::<Thunk<'_>>() };
    let result = (thunk.callback)();
    let commit = result.is_ok();
    thunk.result = Some(result);
    u32::from(commit)
}

/// # Safety
/// ptr/len must name a valid borrowed buffer from atoms_alloc until this call returns.
pub unsafe fn start<F: Future<Output = Result<Value>> + 'static>(
    ptr: u32,
    len: u32,
    handler: fn(Context, Value) -> F,
) -> u64 {
    assert!(TURN.with_borrow(|t| t.is_none()), "turn already active");
    let mut event = unsafe { input(ptr, len) };
    if event["kind"] == "invoke" {
        match atoms_wire::decode::<Value>(event["args"].take()) {
            Ok(args) => event["args"] = args,
            Err(e) => {
                return output(
                    json!({"ok":false,"error":Error::new("invalid_request",e.to_string())}),
                );
            }
        }
    }
    let requests = Rc::new(pending::Requests::default());
    let context = Context::new(Rc::new(WasmHost(requests.clone())), event["atom"].clone());
    poll(Turn {
        requests,
        future: Box::pin(handler(context, event)),
    })
}

/// # Safety
/// The same input lifetime as turn_start applies.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn turn_poll(ptr: u32, len: u32) -> u64 {
    let turn = TURN.take().expect("no turn to poll");
    turn.requests.deliver(unsafe { input(ptr, len) });
    poll(turn)
}

fn poll(mut turn: Turn) -> u64 {
    match turn
        .future
        .as_mut()
        .poll(&mut Task::from_waker(Waker::noop()))
    {
        Poll::Ready(result) => {
            match result
                .and_then(|v| atoms_wire::encode(v).map_err(|e| Error::domain(e.to_string())))
            {
                Ok(v) => output(json!({"ok":true,"result":v})),
                Err(error) => output(json!({"ok":false,"error":error})),
            }
        }
        Poll::Pending => {
            let operation = turn
                .requests
                .next()
                .expect("guest suspended without a host operation");
            TURN.replace(Some(turn));
            output(json!({"pending":operation}))
        }
    }
}
