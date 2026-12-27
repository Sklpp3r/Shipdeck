//! One blocking HTTP agent for the whole app.

use anyhow::{Context, Result};
use std::sync::OnceLock;
use std::time::Duration;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            .user_agent(crate::app::USER_AGENT)
            .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
            .build()
            .new_agent()
    })
}

pub fn get(url: &str, seconds: u64, max_bytes: u64) -> Result<Vec<u8>> {
    get_with(url, &[], seconds, max_bytes)
}

pub fn get_with(url: &str, query: &[(&str, &str)], seconds: u64, max_bytes: u64) -> Result<Vec<u8>> {
    let mut request = agent().get(url);
    for (key, value) in query {
        request = request.query(key, value);
    }
    let host = url.split('/').nth(2).unwrap_or(url).to_string();
    let mut response = request
        .config()
        .timeout_global(Some(Duration::from_secs(seconds)))
        .build()
        .call()
        .with_context(|| format!("could not reach {host}"))?;
    response
        .body_mut()
        .with_config()
        .limit(max_bytes)
        .read_to_vec()
        .with_context(|| format!("download from {host} was interrupted"))
}
