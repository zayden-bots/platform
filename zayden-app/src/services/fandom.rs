use reqwest::{Client, header};
use serde_json::Value;

use super::scrape::BROWSER_USER_AGENT;

pub async fn description(
    client: &Client,
    api: &str,
    title: &str,
) -> Result<Option<String>, reqwest::Error> {
    let body: Value = client
        .get(api)
        .header(header::USER_AGENT, BROWSER_USER_AGENT)
        .query(&[
            ("action", "query"),
            ("prop", "extracts"),
            ("exintro", "1"),
            ("explaintext", "1"),
            ("redirects", "1"),
            ("format", "json"),
            ("titles", title),
        ])
        .send()
        .await?
        .json()
        .await?;

    Ok(first_extract(&body))
}

fn first_extract(body: &Value) -> Option<String> {
    let pages = body.get("query")?.get("pages")?.as_object()?;
    pages.values().find_map(|page| {
        let extract = page.get("extract").and_then(Value::as_str)?.trim();
        (!extract.is_empty()).then(|| extract.to_string())
    })
}
