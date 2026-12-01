//! Native SQLite and explicit fake operations for guest unit tests.
use atoms_guest::{Context, Error, Host, Operation, Result, Value, json};
use rusqlite::{
    Connection, params_from_iter,
    types::{Value as SqlValue, ValueRef},
};
use std::{cell::RefCell, rc::Rc};

type Fake = Box<dyn Fn(Value) -> Result<Value>>;

pub struct Harness {
    db: Connection,
    fake: Fake,
    jobs: RefCell<Vec<Value>>,
}

impl Harness {
    pub fn new(
        migrations: &[&str],
        fake: impl Fn(Value) -> Result<Value> + 'static,
    ) -> Result<Rc<Self>> {
        let mut db = Connection::open_in_memory().map_err(sql_error)?;
        for sql in migrations {
            let tx = db.transaction().map_err(sql_error)?;
            tx.execute_batch(sql).map_err(sql_error)?;
            tx.commit().map_err(sql_error)?;
        }
        Ok(Rc::new(Self {
            db,
            fake: Box::new(fake),
            jobs: RefCell::default(),
        }))
    }

    pub fn context(self: &Rc<Self>, atom_type: &str, id: &str) -> Context {
        Context::new(self.clone(), json!({"type":atom_type,"id":id}))
    }

    pub fn jobs(&self) -> Vec<Value> {
        self.jobs.borrow().clone()
    }

    fn query(&self, msg: &Value) -> Result<Value> {
        let mut stmt = self
            .db
            .prepare(
                msg["sql"]
                    .as_str()
                    .ok_or_else(|| Error::domain("Expected a SQL string"))?,
            )
            .map_err(sql_error)?;
        let bindings = msg["bindings"]
            .as_array()
            .ok_or_else(|| Error::domain("Expected SQL bindings"))?
            .iter()
            .map(to_sql)
            .collect::<Result<Vec<_>>>()?;
        if msg["mode"] == "run" {
            let count = stmt
                .execute(params_from_iter(bindings))
                .map_err(sql_error)?;
            return Ok(json!({"ok":true,"rows_written":count}));
        }
        let names: Vec<_> = stmt.column_names().iter().map(|n| n.to_string()).collect();
        let mut rows = stmt.query(params_from_iter(bindings)).map_err(sql_error)?;
        let mut result = Vec::new();
        while let Some(row) = rows.next().map_err(sql_error)? {
            let mut map = serde_json::Map::new();
            for (i, column) in names.iter().enumerate() {
                let value = match row.get_ref(i).map_err(sql_error)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(n) if n.unsigned_abs() >= (1 << 53) => {
                        return Err(Error::new(
                            "integer_precision_lost",
                            "Read a wide SQLite integer as text",
                        ));
                    }
                    ValueRef::Integer(n) => json!(n),
                    ValueRef::Real(n) => json!(n),
                    ValueRef::Text(bytes) => {
                        json!(std::str::from_utf8(bytes).map_err(|e| Error::domain(e.to_string()))?)
                    }
                    ValueRef::Blob(_) => {
                        return Err(Error::domain("BLOB not supported by native harness"));
                    }
                };
                map.insert(column.clone(), value);
            }
            result.push(Value::Object(map));
        }
        Ok(json!({"ok":true,"rows":result}))
    }
}

fn sql_error(err: rusqlite::Error) -> Error {
    Error::new("sql_error", err.to_string())
}

fn to_sql(value: &Value) -> Result<SqlValue> {
    match value {
        Value::Null => Ok(SqlValue::Null),
        Value::String(s) => Ok(SqlValue::Text(s.clone())),
        Value::Bool(b) => Ok(SqlValue::Integer(i64::from(*b))),
        Value::Number(n) => Ok(SqlValue::Real(
            n.as_f64()
                .ok_or_else(|| Error::domain("Invalid SQL number"))?,
        )),
        Value::Object(m) if m.len() == 1 => m
            .get("$atoms_int64")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .map(SqlValue::Integer)
            .ok_or_else(|| Error::domain("Invalid integer binding")),
        _ => Err(Error::domain("Unsupported SQL binding")),
    }
}

impl Host for Harness {
    fn sync(&self, msg: Value) -> Result<Value> {
        match msg["op"].as_str() {
            Some("sql.exec") => self.query(&msg),
            Some("dispatch.enqueue") => {
                self.jobs.borrow_mut().push(msg);
                Ok(json!({"ok":true}))
            }
            _ => (self.fake)(msg),
        }
    }

    fn transaction(&self, callback: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        if !self.db.is_autocommit() {
            return Err(Error::new("tx_state", "Nested transaction"));
        }
        let initial = self.jobs.borrow().len();
        let tx = self.db.unchecked_transaction().map_err(sql_error)?;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(callback));
        match result {
            Ok(Ok(())) => match tx.commit() {
                Ok(()) => Ok(()),
                Err(e) => {
                    self.jobs.borrow_mut().truncate(initial);
                    Err(sql_error(e))
                }
            },
            Ok(Err(e)) => {
                self.jobs.borrow_mut().truncate(initial);
                Err(e)
            }
            Err(panic) => {
                self.jobs.borrow_mut().truncate(initial);
                std::panic::resume_unwind(panic)
            }
        }
    }

    fn request(&self, msg: Value) -> Operation<'_> {
        Box::pin(async move {
            if !self.db.is_autocommit() {
                return Err(Error::new(
                    "tx_state",
                    "Cannot await a host operation in a transaction",
                ));
            }
            (self.fake)(msg)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::Future,
        task::{Context as Task, Poll, Waker},
    };

    #[test]
    fn callback_failures_report_the_catalog_code_and_a_bounded_body_excerpt() {
        for (status, body, reason) in [
            (
                503,
                format!("ATOMS-E112\r\n{}sensitive-tail", "x".repeat(200)),
                "HTTP 503: ATOMS-E112??",
            ),
            (503, "ATOMS-E111".into(), "ATOMS-E111"),
            (200, "{broken".into(), "invalid callback response"),
            (200, "{}".into(), "result envelope"),
        ] {
            let harness = Harness::new(&[], move |_| Ok(json!({
                "ok":true, "status":status, "body":body, "headers":{"authorization":"sensitive-header"}
            }))).unwrap();
            let ctx = harness.context("RustCounter", "one");
            let mut call = Box::pin(ctx.app("lookup", &[]));
            let Poll::Ready(Err(error)) = call.as_mut().poll(&mut Task::from_waker(Waker::noop()))
            else {
                panic!("expected callback failure");
            };
            assert_eq!(error.code, "atom_exception");
            assert_eq!(error.class.as_deref(), Some("atoms_guest::Error"));
            assert!(
                error.message.contains("ATOMS-E083")
                    && error.message.contains("RustCounter/one::lookup")
            );
            assert!(error.message.contains(reason) && error.message.contains("Fix:"));
            assert!(!error.message.contains("sensitive-"));
            if reason.starts_with("HTTP 503:") {
                assert!(error.message.contains("..."));
            }
        }
    }

    #[test]
    fn nested_transactions_and_async_host_operations_are_rejected_inside_the_trampoline() {
        let harness = Harness::new(&["CREATE TABLE events (value INTEGER)"], |_| {
            panic!("unexpected I/O")
        })
        .unwrap();
        let ctx = harness.context("RustCounter", "one");
        ctx.db()
            .transaction(|tx| {
                let nested = ctx.db().transaction(|_| Ok(())).unwrap_err();
                assert_eq!(nested.code, "tx_state");
                let mut request = Box::pin(ctx.app("lookup", &[]));
                let Poll::Ready(Err(error)) =
                    request.as_mut().poll(&mut Task::from_waker(Waker::noop()))
                else {
                    panic!("a transaction must reject host I/O immediately");
                };
                assert_eq!(error.code, "tx_state");
                tx.execute("INSERT INTO events VALUES (?)", &[json!(1)])?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            ctx.db().query("SELECT value FROM events", &[]).unwrap(),
            vec![json!({"value":1})]
        );
    }

    #[test]
    fn counter_shares_a_transaction_connection_and_rolls_back() {
        let harness = Harness::new(
            &[include_str!("../../counter/migrations/001_counter.sql")],
            |_| Ok(Value::Null),
        )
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
}
