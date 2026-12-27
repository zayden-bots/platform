use std::borrow::Cow;

use serde_json::{Value, json};
use serenity::all::ModalComponent;
use zayden_core::parse_modal_components;

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
fn submitted(components: &[Value]) -> Vec<ModalComponent> {
    let labels: Vec<Value> = components
        .iter()
        .enumerate()
        .map(|(id, component)| json!({ "type": 18, "id": id, "component": component }))
        .collect();
    serde_json::from_str(&json!(labels).to_string()).expect("Discord's modal format")
}

#[test]
fn every_kind_of_input_keeps_its_values() {
    let components = submitted(&[
        json!({ "type": 4, "id": 1, "custom_id": "item", "value": "GPU" }),
        json!({ "type": 21, "id": 2, "custom_id": "payer", "value": "buyer" }),
        json!({ "type": 21, "id": 3, "custom_id": "unset", "value": null }),
        json!({
            "type": 22, "id": 4, "custom_id": "options", "values": ["pickup", "drives"]
        }),
        json!({ "type": 22, "id": 5, "custom_id": "none", "values": [] }),
        json!({ "type": 23, "id": 6, "custom_id": "agreed", "value": true }),
        json!({ "type": 23, "id": 7, "custom_id": "declined", "value": false }),
        json!({ "type": 19, "id": 8, "custom_id": "files", "values": ["11", "12"] }),
    ]);

    let inputs = parse_modal_components(&components);

    for (id, expected) in [
        ("item", vec!["GPU"]),
        ("payer", vec!["buyer"]),
        ("unset", vec![]),
        ("options", vec!["pickup", "drives"]),
        ("none", vec![]),
        ("agreed", vec!["true"]),
        ("declined", vec!["false"]),
        ("files", vec!["11", "12"]),
    ] {
        let expected: Vec<Cow<'_, str>> =
            expected.into_iter().map(Cow::Borrowed).collect();
        assert_eq!(inputs.get(id), Some(&expected), "{id}");
    }
    assert_eq!(inputs.len(), 8);
}
