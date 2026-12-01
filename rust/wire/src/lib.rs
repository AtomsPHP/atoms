//! JSON shared by application clients and guests. Only the invoke/SQL boundary uses integer tags.
//! Signed callbacks and structured WebSocket frames carry ordinary JSON integers.

mod catalog;
pub use catalog::catalog;

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::fmt;

const TAG: &str = "$atoms_int64";
const SAFE_MAX: i64 = (1 << 53) - 1;

#[derive(Debug)]
pub struct WireError(String);

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for WireError {}
impl From<serde_json::Error> for WireError {
    fn from(e: serde_json::Error) -> Self {
        Self(e.to_string())
    }
}

/// Encode a serde DTO, enum backing value, scalar, list, or string-keyed map for invocation.
pub fn encode<T: Serialize>(value: T) -> Result<Value, WireError> {
    // JSON serializers turn NaN and infinity into null. Inspect serde's typed
    // scalar values before conversion so an invalid argument cannot become a
    // valid, different argument anywhere inside a DTO.
    let tree = serde_value::to_value(value).map_err(|e| WireError(e.to_string()))?;
    validate(&tree)?;
    let mut value: Value = tree
        .deserialize_into()
        .map_err(|e| WireError(e.to_string()))?;
    convert(&mut value, true)?;
    Ok(value)
}

fn validate(value: &serde_value::Value) -> Result<(), WireError> {
    use serde_value::Value as V;
    match value {
        V::F64(n) if !n.is_finite() => Err(WireError("Non-finite float".into())),
        V::F32(n) if !n.is_finite() => Err(WireError("Non-finite float".into())),
        V::Newtype(child) | V::Option(Some(child)) => validate(child),
        V::Seq(items) => items.iter().try_for_each(validate),
        V::Map(fields) => {
            for (key, child) in fields {
                if !matches!(key, V::String(_) | V::Char(_)) {
                    return Err(WireError("Map keys must be strings".into()));
                }
                validate(child)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

pub fn decode<T: DeserializeOwned>(mut value: Value) -> Result<T, WireError> {
    convert(&mut value, false)?;
    Ok(serde_json::from_value(value)?)
}

fn convert(value: &mut Value, outgoing: bool) -> Result<(), WireError> {
    match value {
        Value::Object(map) if map.contains_key(TAG) => {
            if outgoing || map.len() != 1 {
                return Err(WireError("Reserved $atoms_int64 object".into()));
            }
            let text = map[TAG]
                .as_str()
                .ok_or_else(|| WireError("Invalid int64 tag".into()))?;
            let n: i64 = text
                .parse()
                .map_err(|_| WireError("Integer outside signed 64-bit range".into()))?;
            if text != n.to_string() {
                return Err(WireError("Invalid int64 decimal".into()));
            }
            *value = n.into();
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                convert(item, outgoing)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                convert(item, outgoing)?;
            }
        }
        Value::Number(n) => {
            // arbitrary_precision keeps even an overflowing integer token out of the float path.
            let decimal = n.to_string();
            if !decimal.contains(['.', 'e', 'E']) {
                let integer: i64 = decimal
                    .parse()
                    .map_err(|_| WireError("Integer outside signed 64-bit range".into()))?;
                if outgoing && !(-SAFE_MAX..=SAFE_MAX).contains(&integer) {
                    *value = json!({ TAG: decimal });
                }
            } else if !n.as_f64().is_some_and(f64::is_finite) {
                return Err(WireError("Non-finite number".into()));
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_signed_limits_and_objects_roundtrip() {
        let original = json!([{}, [], null, {"n":[i64::MAX, i64::MIN, SAFE_MAX]}, 0.25]);
        let wire = encode(&original).unwrap();
        assert_eq!(
            wire[3]["n"],
            json!([{TAG:i64::MAX.to_string()},{TAG:i64::MIN.to_string()},SAFE_MAX])
        );
        assert_eq!(decode::<Value>(wire).unwrap(), original);
        assert!(encode(u64::MAX).is_err());
        assert!(encode([Some(f64::NAN)]).is_err());
        assert!(encode(std::collections::BTreeMap::from([(17, "value")])).is_err());
        assert_eq!(encode([None::<f64>]).unwrap(), json!([null]));
        assert!(decode::<Value>(json!({TAG:"9223372036854775808"})).is_err());
    }
}

/// A serde field adapter for the PHP boundary's RFC 3339 date with six
/// fractional digits and a numeric offset. Use #[serde(with = "atoms_wire::date")].
pub mod date {
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _, ser::Error as _};
    pub use time::OffsetDateTime;
    use time::{
        format_description::{BorrowedFormatItem, well_known::Rfc3339},
        macros::format_description,
    };

    const FORMAT: &[BorrowedFormatItem<'static>] = format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:6][offset_hour sign:mandatory]:[offset_minute]"
    );

    pub fn serialize<S: Serializer>(
        value: &OffsetDateTime,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if value.nanosecond() % 1_000 != 0
            || value.offset().seconds_past_minute() != 0
            || !(0..=9999).contains(&value.year())
        {
            return Err(S::Error::custom(
                "Date must fit PHP RFC 3339 microsecond and minute-offset precision",
            ));
        }
        let text = value.format(FORMAT).map_err(S::Error::custom)?;
        serializer.serialize_str(&text)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<OffsetDateTime, D::Error> {
        let text = String::deserialize(deserializer)?;
        OffsetDateTime::parse(&text, &Rfc3339).map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod dto_tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    #[serde(rename_all = "snake_case")]
    enum State {
        Ready,
        Waiting,
    }
    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct Row {
        state: State,
        #[serde(with = "date")]
        at: date::OffsetDateTime,
    }

    #[test]
    fn serde_dtos_dates_and_enum_values_match_php() {
        let row = Row {
            state: State::Ready,
            at: date::OffsetDateTime::UNIX_EPOCH,
        };
        let wire = encode(&row).unwrap();
        assert_eq!(
            wire,
            json!({"state":"ready","at":"1970-01-01T00:00:00.000000+00:00"})
        );
        assert_eq!(decode::<Row>(wire).unwrap(), row);
        assert!(
            encode(Row {
                state: State::Ready,
                at: date::OffsetDateTime::from_unix_timestamp_nanos(1).unwrap()
            })
            .is_err()
        );
    }
}
