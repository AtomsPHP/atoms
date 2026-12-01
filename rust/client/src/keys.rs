use crate::Error;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::Rng;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

/// Derived material only. Keys deliberately do not implement Debug or Serialize.
#[derive(Clone)]
pub struct Keys {
    bearer: String,
    callback: [u8; 32],
    ticket: [u8; 32],
    resume: [u8; 32],
}

impl Keys {
    pub fn from_base64(root: &str) -> Result<Self, Error> {
        let invalid = || Error::catalog("ATOMS-E105", &[]);
        let decoded = STANDARD.decode(root.trim_ascii()).map_err(|_| invalid())?;
        if decoded.len() != 32 {
            return Err(invalid());
        }
        let hkdf = Hkdf::<Sha256>::new(None, &decoded);
        let derive = |label: &[u8]| {
            let mut bytes = [0; 32];
            hkdf.expand(label, &mut bytes).expect("32 byte HKDF output");
            bytes
        };
        Ok(Self {
            bearer: STANDARD.encode(derive(b"atoms/bearer/v1")),
            callback: derive(b"atoms/callback/v1"),
            ticket: derive(b"atoms/ws-ticket/v1"),
            resume: derive(b"atoms/ws-resume/v1"),
        })
    }

    pub fn bearer(&self) -> &str {
        &self.bearer
    }
    pub fn callback_key(&self) -> &[u8; 32] {
        &self.callback
    }

    pub fn ticket(
        &self,
        atom_type: &str,
        id: &str,
        claims: &BTreeMap<String, String>,
        ttl_ms: u64,
    ) -> Result<Ticket, Error> {
        let payload = Initial::new(atom_type, id, claims, ttl_ms, now_ms()?, rand::random())?;
        self.sign_ticket(&payload)
    }

    fn sign_ticket(&self, payload: &Initial<'_>) -> Result<Ticket, Error> {
        Ok(Ticket {
            value: sign(payload, "v1", &self.ticket, payload.t, payload.i)?,
            expires_at: payload.exp,
        })
    }

    /// Issue a new grant for one tab using this login's host-only cookie.
    pub fn resumable_ticket(
        &self,
        atom_type: &str,
        id: &str,
        cookie: &ResumeCookie,
        claims: &BTreeMap<String, String>,
        ttl_ms: u64,
        resume_ttl_ms: u64,
    ) -> Result<ResumableTicket, Error> {
        let now = now_ms()?;
        let payload = Initial::new(atom_type, id, claims, ttl_ms, now, rand::random())?;
        self.sign_resumable(&payload, cookie, now, resume_ttl_ms)
    }

    fn sign_resumable(
        &self,
        initial: &Initial<'_>,
        cookie: &ResumeCookie,
        now: u64,
        resume_ttl_ms: u64,
    ) -> Result<ResumableTicket, Error> {
        #[derive(Serialize)]
        struct Admission<'a> {
            #[serde(flatten)]
            initial: &'a Initial<'a>,
            b: &'a str,
            #[serde(rename = "rExp")]
            resume_exp: u64,
            iat: u64,
        }
        #[derive(Serialize)]
        struct Resume<'a> {
            t: &'a str,
            i: &'a str,
            exp: u64,
            jti: &'a str,
            b: &'a str,
        }

        let (t, i) = (initial.t, initial.i);
        let exp = expiry(t, i, now, resume_ttl_ms)?;
        if exp < initial.exp {
            return Err(invalid(
                t,
                i,
                "Resume window must cover initial ticket lifetime",
            ));
        }
        let binding = hex::encode(Sha256::digest(cookie.value().as_bytes()));
        let admission = Admission {
            initial,
            b: &binding,
            resume_exp: exp,
            iat: now,
        };
        let resume = Resume {
            t,
            i,
            exp,
            jti: &initial.jti,
            b: &binding,
        };
        Ok(ResumableTicket {
            ticket: sign(&admission, "v2", &self.ticket, t, i)?,
            resume: sign(&resume, "r1", &self.resume, t, i)?,
            grant_id: initial.jti.clone(),
            expires_at: initial.exp,
            resume_expires_at: exp,
        })
    }
}

fn invalid(atom_type: &str, id: &str, reason: &str) -> Error {
    Error::catalog(
        "ATOMS-E068",
        &[("type", atom_type), ("id", id), ("reason", reason)],
    )
}

fn now_ms() -> Result<u64, Error> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .map_err(|_| Error::invalid("Cannot read epoch time"))
}

fn expiry(atom_type: &str, id: &str, now: u64, ttl: u64) -> Result<u64, Error> {
    now.checked_add(ttl)
        .filter(|exp| ttl > 0 && *exp <= 9_007_199_254_740_991)
        .ok_or_else(|| {
            invalid(
                atom_type,
                id,
                "Expiry is outside the valid epoch millisecond range",
            )
        })
}

#[derive(Serialize)]
struct Initial<'a> {
    t: &'a str,
    i: &'a str,
    exp: u64,
    jti: String,
    claims: &'a BTreeMap<String, String>,
}

impl<'a> Initial<'a> {
    fn new(
        atom_type: &'a str,
        id: &'a str,
        claims: &'a BTreeMap<String, String>,
        ttl_ms: u64,
        now_ms: u64,
        nonce: [u8; 16],
    ) -> Result<Self, Error> {
        if atom_type.is_empty()
            || atom_type.starts_with(|c: char| c.is_ascii_digit())
            || !atom_type
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || id.is_empty()
        {
            return Err(invalid(atom_type, id, "Invalid Atom type or ID"));
        }
        if ttl_ms == 0 {
            return Err(invalid(atom_type, id, "Lifetime must be positive"));
        }
        if claims.len() > 16
            || claims.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>() > 2048
            || claims.contains_key("ticket")
            || claims.contains_key("channels")
        {
            return Err(invalid(
                atom_type,
                id,
                "Claims exceed ticket limits or use a reserved key",
            ));
        }
        Ok(Self {
            t: atom_type,
            i: id,
            exp: now_ms
                .checked_add(ttl_ms)
                .ok_or_else(|| invalid(atom_type, id, "Expiry is out of range"))?,
            jti: hex::encode(nonce),
            claims,
        })
    }
}

fn sign(
    payload: &impl Serialize,
    version: &str,
    key: &[u8; 32],
    atom_type: &str,
    id: &str,
) -> Result<String, Error> {
    let segment = URL_SAFE_NO_PAD.encode(
        serde_json::to_vec(payload).map_err(|_| invalid(atom_type, id, "Invalid payload"))?,
    );
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("32 byte HMAC key");
    mac.update(version.as_bytes());
    mac.update(b"\n");
    mac.update(segment.as_bytes());
    let value = format!(
        "{version}.{segment}.{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    );
    if value.len() > 8192 {
        return Err(invalid(atom_type, id, "Ticket exceeds 8192 bytes"));
    }
    Ok(value)
}

pub struct ResumableTicket {
    pub ticket: String,
    pub resume: String,
    pub grant_id: String,
    pub expires_at: u64,
    pub resume_expires_at: u64,
}

/// Host-only binding. Keep its value in the server-side login session.
pub struct ResumeCookie(String);

impl ResumeCookie {
    pub const NAME: &'static str = "__Host-atoms-resume";

    pub fn for_session(saved_value: Option<&str>) -> Self {
        match saved_value {
            Some(value) if is_lower_hex(value, 64) => Self(value.to_owned()),
            _ => Self(hex::encode(rand::thread_rng().r#gen::<[u8; 32]>())),
        }
    }

    pub fn value(&self) -> &str {
        &self.0
    }

    pub fn set_cookie_header(&self) -> String {
        format!(
            "{}={}; Path=/; Secure; HttpOnly; SameSite=Strict",
            Self::NAME,
            self.value()
        )
    }
}

pub(crate) fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub struct Ticket {
    pub value: String,
    pub expires_at: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn root_validation_names_the_setting_without_repeating_it() {
        for input in ["", "invalid!root", "YQ=="] {
            let message = Keys::from_base64(input)
                .err()
                .expect("invalid root")
                .to_string();
            assert!(message.contains("ATOMS-E105"));
            assert!(message.contains("Fix:"));
            if !input.is_empty() {
                assert!(!message.contains(input));
            }
        }
    }

    #[test]
    fn resumable_credentials_match_the_cross_language_vector() {
        let keys = Keys::from_base64("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=").unwrap();
        let cookie = ResumeCookie::for_session(Some(
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
        ));
        let now = 1755200000000;
        let claims = BTreeMap::from([("client_id".into(), "u-42".into())]);
        let payload = Initial::new(
            "Room",
            "vector-3",
            &claims,
            60000,
            now,
            std::array::from_fn(|i| i as u8),
        )
        .unwrap();
        let pair = keys
            .sign_resumable(&payload, &cookie, now, 3600000)
            .unwrap();
        assert_eq!(pair.expires_at, 1755200060000);
        assert_eq!(pair.resume_expires_at, 1755203600000);
        assert_eq!(pair.grant_id, "000102030405060708090a0b0c0d0e0f");
        assert!(
            pair.ticket.starts_with("v2.")
                && pair
                    .ticket
                    .ends_with(".FUmuT3E3xgmx5JJIATqCU4P3AlGoAf_IkXQpQYfzc9Y")
        );
        assert!(
            pair.resume.starts_with("r1.")
                && pair
                    .resume
                    .ends_with(".Krzi1gtpRYiTW-fPsFbTmh1PbS6L0_mF1CWHMtlwvTQ")
        );
        assert!(keys.sign_resumable(&payload, &cookie, now, 59999).is_err());
    }

    #[test]
    fn session_cookie_is_reused_for_independent_grants() {
        let keys = Keys::from_base64("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=").unwrap();
        let first = ResumeCookie::for_session(None);
        let second = ResumeCookie::for_session(Some(first.value()));
        assert_eq!(first.value(), second.value());
        assert!(is_lower_hex(first.value(), 64));
        assert_eq!(
            first.set_cookie_header(),
            format!(
                "__Host-atoms-resume={}; Path=/; Secure; HttpOnly; SameSite=Strict",
                first.value()
            )
        );
        let claims = BTreeMap::new();
        let a = keys
            .resumable_ticket("Room", "a", &first, &claims, 1000, 10000)
            .unwrap();
        let b = keys
            .resumable_ticket("Room", "a", &second, &claims, 1000, 10000)
            .unwrap();
        assert_ne!(a.grant_id, b.grant_id);
    }

    #[test]
    fn published_tickets_match_both_vectors() {
        let keys = Keys::from_base64("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=").unwrap();
        assert_eq!(
            keys.bearer(),
            "Dx6RY9LS43pOQhM4PMdaUWx3lk9mfyiiJZFfJtvl9E0="
        );
        assert_eq!(
            STANDARD.encode(keys.callback_key()),
            "o5hmDR6tAEEoECTVtZm/BT1yzFkGWZYcDXXI/V1cYSM="
        );
        assert_eq!(
            STANDARD.encode(keys.ticket),
            "oAhR1o7PQdNULciqv8FZkgnlJ89a48C5wpdSEMXHBoA="
        );
        let vectors = include_str!("../tests/fixtures/ws-ticket-protocol.md");
        let nonce = std::array::from_fn(|i| i as u8);
        let claims = BTreeMap::from([
            ("client_id".into(), "u-42".into()),
            ("name".into(), "Zoë ✨".into()),
            ("path".into(), "a/b".into()),
        ]);
        for (id, claims) in [("vector-1", claims), ("vector-2", BTreeMap::new())] {
            let payload = Initial::new("Room", id, &claims, 60000, 1755200000000, nonce).unwrap();
            let ticket = keys.sign_ticket(&payload).unwrap();
            assert!(vectors.lines().any(|line| line == ticket.value));
        }
    }
}
