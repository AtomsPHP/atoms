//! SQLite-backed Counter, also used by the guest capability conformance suite.
use atoms_guest::{Context, Error, RawValue, Result, Value, json};

const READ: &str = "SELECT value FROM counter WHERE id = 1";
const ADD: &str = "UPDATE counter SET value = value + ? WHERE id = 1";

pub async fn handle(ctx: Context, event: Value) -> Result<Value> {
    match event["kind"].as_str() {
        Some("invoke") => invoke(ctx, event).await,
        Some("ws.connect") => {
            let conn = event["conn"]["id"].as_str().unwrap();
            let params = &event["params"];
            match params["admission"].as_str() {
                Some("throw") => return Err(Error::domain("Admission denied")),
                Some("close") => ctx.close(conn, 1008, "Admission denied")?,
                _ if params["probe"] == "resume" => {
                    let state = &ctx.db().query(READ, &[])?[0]["value"];
                    ctx.send_json(
                        conn,
                        &json!({"conn": conn, "params": params, "state": state}),
                    )?;
                }
                _ => ctx.send(conn, "connected")?,
            }
            Ok(Value::Null)
        }
        Some("ws.message") => {
            let conn = event["conn"]["id"].as_str().unwrap();
            match event["payload"].as_str().unwrap_or("") {
                "kick" => ctx.close(conn, 1008, "Access revoked")?,
                "wide" => ctx.send_json(conn, &json!({"wide":i64::MAX}))?,
                "binary" => ctx.send_binary(conn, &[0, 255])?,
                text if text.starts_with("json:") || text.starts_with("broadcast:") => {
                    let (operation, data) = text.split_once(':').unwrap();
                    let payload = RawValue::from_string(data.to_owned())
                        .map_err(|e| Error::domain(e.to_string()))?;
                    let result = if operation == "json" {
                        ctx.send_json(conn, &*payload)
                    } else {
                        ctx.broadcast("room", &*payload)
                    };
                    if let Err(error) = result {
                        // Acknowledges the rejection on the test socket so the
                        // conformance suite can distinguish it from a silent drop.
                        ctx.send(conn, &error.code)?;
                    }
                }
                text => ctx.send(conn, text)?,
            }
            Ok(Value::Null)
        }
        Some("timer") => {
            ctx.db().execute(ADD, &[json!(1)])?;
            Ok(Value::Null)
        }
        Some("activate" | "deactivate" | "ws.close") => Ok(Value::Null),
        _ => Err(Error::domain("Unknown event")),
    }
}

async fn invoke(ctx: Context, event: Value) -> Result<Value> {
    let args = &event["args"];
    match event["method"].as_str().unwrap_or("") {
        "increment" => ctx.db().transaction(|tx| {
            tx.execute(ADD, &[args[0].clone()])?;
            Ok(tx.query(READ, &[])?[0]["value"].clone())
        }),
        "getValue" => Ok(ctx.db().query(READ, &[])?[0]["value"].clone()),
        "rollback" | "trap" => ctx.db().transaction(|tx| {
            tx.execute(ADD, &[json!(1)])?;
            if event["method"] == "trap" {
                panic!("Counter trapped in a transaction")
            }
            Err(Error::domain("Rolled back"))
        }),
        "failAfterWrite" => {
            ctx.db().execute(ADD, &[json!(1)])?;
            Err(Error::new("counter_write_failed", "Failed after commit"))
        }
        "reserved" => Ok(json!(ctx.db().query("SELECT key FROM __atoms_meta", &[])?)),
        "wideRead" => Ok(json!(ctx.db().query("SELECT ? AS n", &[json!(i64::MAX)])?)),
        "wideText" => Ok(ctx
            .db()
            .query("SELECT CAST(? AS TEXT) AS n", &[json!(i64::MAX)])?[0]["n"]
            .clone()),
        "config" => ctx.config(args[0].as_str().unwrap()),
        "app" => {
            ctx.app(args[0].as_str().unwrap(), args[1].as_array().unwrap())
                .await
        }
        "job" => ctx.db().transaction(|tx| {
            tx.dispatch(args[0].as_str().unwrap(), args[1].as_object().unwrap())?;
            if args[2] == false {
                return Err(Error::domain("Job rolled back"));
            }
            Ok(Value::Null)
        }),
        "http" => Ok(json!(
            ctx.http("GET", args[0].as_str().unwrap(), &[], None)
                .await?
        )),
        "schedule" => {
            ctx.schedule(args[0].as_str().unwrap(), args[1].as_i64().unwrap())?;
            Ok(Value::Null)
        }
        "scheduledAt" => Ok(json!(ctx.scheduled_at(args[0].as_str().unwrap())?)),
        "cancel" => {
            ctx.cancel(args[0].as_str().unwrap())?;
            Ok(Value::Null)
        }
        "broadcast" => {
            ctx.broadcast(args[0].as_str().unwrap(), &args[1])?;
            Ok(Value::Null)
        }
        _ => Err(Error::new("method_not_found", "Unknown Counter method")),
    }
}

atoms_guest::export_atom!(handle, "../atom.json");
