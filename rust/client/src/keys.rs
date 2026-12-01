use crate::Error;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::Rng;
use serde::Serialize;
use sha2::Sha256;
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
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::invalid("Cannot read epoch time"))?
            .as_millis();
        self.sign(
            atom_type,
            id,
            claims,
            ttl_ms,
            now as u64,
            rand::thread_rng().r#gen(),
        )
    }

    fn sign(
        &self,
        atom_type: &str,
        id: &str,
        claims: &BTreeMap<String, String>,
        ttl_ms: u64,
        now_ms: u64,
        nonce: [u8; 16],
    ) -> Result<Ticket, Error> {
        let invalid = |reason| {
            Error::catalog(
                "ATOMS-E068",
                &[("type", atom_type), ("id", id), ("reason", reason)],
            )
        };
        if atom_type.is_empty()
            || atom_type.starts_with(|c: char| c.is_ascii_digit())
            || !atom_type
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || id.is_empty()
        {
            return Err(invalid("Invalid Atom type or ID"));
        }
        if ttl_ms == 0 {
            return Err(invalid("Lifetime must be positive"));
        }
        if claims.len() > 16
            || claims.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>() > 2048
            || claims.contains_key("ticket")
            || claims.contains_key("channels")
        {
            return Err(invalid("Claims exceed ticket limits or use a reserved key"));
        }
        #[derive(Serialize)]
        struct Payload<'a> {
            t: &'a str,
            i: &'a str,
            exp: u64,
            jti: String,
            claims: &'a BTreeMap<String, String>,
        }
        let expires_at = now_ms
            .checked_add(ttl_ms)
            .ok_or_else(|| invalid("Expiry is out of range"))?;
        let payload = Payload {
            t: atom_type,
            i: id,
            exp: expires_at,
            jti: hex::encode(nonce),
            claims,
        };
        let segment = URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&payload).map_err(|_| invalid("Invalid payload"))?);
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.ticket).expect("32 byte HMAC key");
        mac.update(b"v1\n");
        mac.update(segment.as_bytes());
        let value = format!(
            "v1.{segment}.{}",
            URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
        );
        if value.len() > 8192 {
            return Err(invalid("Ticket exceeds 8192 bytes"));
        }
        Ok(Ticket { value, expires_at })
    }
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
            let ticket = keys
                .sign("Room", id, &claims, 60000, 1755200000000, nonce)
                .unwrap();
            assert!(vectors.lines().any(|line| line == ticket.value));
        }
    }
}
