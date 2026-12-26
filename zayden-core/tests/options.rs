use serde_json::json;
use serenity::all::CommandData;
use zayden_core::get_option_str;

#[test]
fn text_options_are_not_logged() {
    let data: CommandData = serde_json::from_value(json!({
        "id": "1",
        "name": "voice",
        "type": 1,
        "options": [{
            "name": "join",
            "type": 1,
            "options": [
                { "name": "pass", "type": 3, "value": "hünter2" },
                { "name": "limit", "type": 4, "value": 5 }
            ]
        }]
    }))
    .unwrap();

    let logged = get_option_str(&data.options());

    assert_eq!(logged, " join pass: Text(7 characters) limit: Integer(5)");
}
