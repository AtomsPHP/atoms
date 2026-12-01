//! Messages and fixes shared across the application and guest boundaries.
use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Deserialize)]
struct Catalog {
    errors: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    code: String,
    message: String,
    fix: String,
}

pub fn catalog(code: &str, params: &[(&str, &str)]) -> String {
    static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../../../packages/core/resources/errors.json"))
            .expect("valid Atoms catalog")
    });
    let Some(entry) = CATALOG.errors.iter().find(|e| e.code == code) else {
        return code.into();
    };
    let mut message = entry.message.clone();
    for (name, value) in params {
        message = message.replace(&format!("{{{name}}}"), value);
    }
    format!("{code}: {message} Fix: {}", entry.fix)
}
