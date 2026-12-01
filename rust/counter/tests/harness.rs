#![cfg(not(target_arch = "wasm32"))]

use atoms_guest::{Value, json};
use atoms_harness::Harness;
use std::{
    future::Future,
    task::{Context as Task, Poll, Waker},
};

#[test]
fn counter_shares_a_transaction_connection_and_rolls_back() {
    let harness = Harness::new(&[include_str!("../migrations/001_counter.sql")], |_| {
        Ok(Value::Null)
    })
    .unwrap();
    let call = |method, args| {
        let mut turn = Box::pin(atoms_counter::handle(
            harness.context("RustCounter", "one"),
            json!({
                "kind":"invoke","method":method,"args":args
            }),
        ));
        match turn.as_mut().poll(&mut Task::from_waker(Waker::noop())) {
            Poll::Ready(outcome) => outcome,
            Poll::Pending => panic!("native fake must resolve immediately"),
        }
    };
    assert_eq!(call("increment", json!([3])).unwrap(), 3);
    assert_eq!(
        call("rollback", json!([])).unwrap_err().code,
        "atom_exception"
    );
    assert_eq!(call("getValue", json!([])).unwrap(), 3);
    assert!(call("job", json!(["report", {}, false])).is_err());
    assert!(harness.jobs().is_empty());
    assert!(call("job", json!(["report", {}, true])).is_ok());
    assert_eq!(harness.jobs().len(), 1);
}
