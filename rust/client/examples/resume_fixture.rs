//! Application-side issuer used by the local browser acceptance test.
use atoms_client::{Keys, ResumeCookie};
use std::{collections::BTreeMap, env};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().collect();
    let cookie = ResumeCookie::for_session(env::var("TEST_SESSION_BINDING").ok().as_deref());
    let keys = Keys::from_base64(&env::var("ATOMS_SHARED_SECRET")?)?;
    let claims = BTreeMap::from([("player".to_string(), "alice".to_string())]);
    let grant = keys.resumable_ticket(
        &args[1],
        &args[2],
        &cookie,
        &claims,
        args[3].parse()?,
        args[4].parse()?,
    )?;
    println!(
        "{}",
        serde_json::json!({
            "ticket": grant.ticket, "resume": grant.resume, "grantId": grant.grant_id,
            "expiresAt": grant.expires_at, "setCookie": cookie.set_cookie_header(), "binding": cookie.value()
        })
    );
    Ok(())
}
