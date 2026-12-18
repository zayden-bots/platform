use reqwest::Client;
use serde::Deserialize;

use crate::error::CfProxyError;

const MAX_TIMEOUT_MS: u32 = 60_000;

#[derive(Debug, Clone, Deserialize)]
pub struct Cookie {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct Solution {
    pub html: String,
    pub user_agent: String,
    pub cookies: Vec<Cookie>,
}

#[derive(Deserialize)]
struct Response {
    status: String,
    message: String,
    solution: Option<RawSolution>,
}

#[derive(Deserialize)]
struct RawSolution {
    response: String,
    #[serde(default, rename = "userAgent")]
    user_agent: String,
    #[serde(default)]
    cookies: Vec<Cookie>,
}

pub async fn get(
    client: &Client,
    endpoint: &str,
    url: &str,
) -> Result<Solution, CfProxyError> {
    let body = serde_json::json!({
        "cmd": "request.get",
        "url": url,
        "maxTimeout": MAX_TIMEOUT_MS,
    });
    let resp: Response =
        client.post(endpoint).json(&body).send().await?.json().await?;

    if resp.status != "ok" {
        return Err(CfProxyError::Rejected(resp.message));
    }
    let solution = resp.solution.ok_or(CfProxyError::MissingSolution)?;
    Ok(Solution {
        html: solution.response,
        user_agent: solution.user_agent,
        cookies: solution.cookies,
    })
}
