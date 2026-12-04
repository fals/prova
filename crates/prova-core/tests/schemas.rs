//! Committed JSON Schemas must match the Rust contract types.
//! Regenerate with `PROVA_UPDATE_SCHEMAS=1 cargo test --test schemas`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

fn check(name: &str, schema: schemars::Schema) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas")
        .join(name);
    let generated = serde_json::to_string_pretty(&schema).expect("serialize") + "\n";
    if std::env::var_os("PROVA_UPDATE_SCHEMAS").is_some() {
        std::fs::write(&path, &generated).expect("write schema");
        return;
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        committed == generated,
        "{name} is out of date; run PROVA_UPDATE_SCHEMAS=1 cargo test --test schemas"
    );
}

#[test]
fn schemas_are_current() {
    check(
        "event.v1.json",
        schemars::schema_for!(prova_core::model::Event),
    );
    check(
        "exp-export.v1.json",
        schemars::schema_for!(prova_core::exp_export::ExpExport),
    );
    check(
        "exp-status.v1.json",
        schemars::schema_for!(prova_core::experiment::Report),
    );
    check(
        "exp-list.v1.json",
        schemars::schema_for!(Vec<prova_core::exp_view::ListRow>),
    );
}
