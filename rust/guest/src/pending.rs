//! One host call crosses the Wasm boundary at a time. Each future owns its
//! reply slot, so cancelling or polling another future cannot consume that reply.
use std::{
    cell::RefCell,
    collections::VecDeque,
    future::{Future, poll_fn},
    rc::{Rc, Weak},
    task::{Poll, Waker},
};

use super::Value;

struct Reply {
    value: Option<Value>,
    waker: Waker,
}

#[derive(Default)]
pub(super) struct Requests {
    queued: RefCell<VecDeque<(Value, Weak<RefCell<Reply>>)>>,
    waiting: RefCell<Option<Weak<RefCell<Reply>>>>,
}

impl Requests {
    pub(super) fn request(&self, message: Value) -> impl Future<Output = Value> + '_ {
        let mut message = Some(message);
        let mut slot = None;
        poll_fn(move |task| {
            let slot = slot.get_or_insert_with(|| {
                let slot = Rc::new(RefCell::new(Reply {
                    value: None,
                    waker: task.waker().clone(),
                }));
                self.queued
                    .borrow_mut()
                    .push_back((message.take().unwrap(), Rc::downgrade(&slot)));
                slot
            });
            let mut reply = slot.borrow_mut();
            if let Some(value) = reply.value.take() {
                return Poll::Ready(value);
            }
            reply.waker.clone_from(task.waker());
            Poll::Pending
        })
    }

    pub(super) fn next(&self) -> Option<Value> {
        assert!(
            self.waiting.borrow().is_none(),
            "host call already in flight"
        );
        while let Some((message, slot)) = self.queued.borrow_mut().pop_front() {
            if slot.strong_count() != 0 {
                self.waiting.replace(Some(slot));
                return Some(message);
            }
        }
        None
    }

    pub(super) fn deliver(&self, response: Value) {
        let slot = self.waiting.take().expect("no host call awaiting a reply");
        if let Some(slot) = slot.upgrade() {
            let waker = {
                let mut reply = slot.borrow_mut();
                reply.value = Some(response);
                reply.waker.clone()
            };
            waker.wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::Context;

    #[test]
    fn concurrent_and_cancelled_operations_keep_their_own_responses() {
        let requests = Requests::default();
        let mut task = Context::from_waker(Waker::noop());
        let mut first = Box::pin(requests.request(Value::from("first")));
        let mut cancelled = Box::pin(requests.request(Value::from("cancelled")));
        let mut last = Box::pin(requests.request(Value::from("last")));
        assert!(first.as_mut().poll(&mut task).is_pending());
        assert!(cancelled.as_mut().poll(&mut task).is_pending());
        assert!(last.as_mut().poll(&mut task).is_pending());
        assert_eq!(requests.next(), Some(Value::from("first")));
        drop(cancelled);
        requests.deliver(Value::from(1));
        assert!(last.as_mut().poll(&mut task).is_pending());
        assert_eq!(first.as_mut().poll(&mut task), Poll::Ready(Value::from(1)));
        assert_eq!(requests.next(), Some(Value::from("last")));
        drop(last);
        requests.deliver(Value::from(2));
        assert_eq!(requests.next(), None);
    }
}
