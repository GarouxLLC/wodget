//! Deterministic same-origin host request policy. Session issuance and IO belong to the host.
use std::collections::BTreeMap;
pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; font-src 'none'; base-uri 'none'; form-action 'none'; object-src 'none'; frame-ancestors 'none'";
pub const COOKIE_NAME: &str = "__Host-interface";
pub struct Session {
    pub token: String,
    pub csrf: String,
    pub epoch: u64,
    pub expires_at: u64,
}
impl Session {
    pub fn authorizes(
        &self,
        origin: &str,
        method: &str,
        headers: &BTreeMap<String, String>,
        epoch: u64,
        now: u64,
    ) -> bool {
        if now >= self.expires_at
            || epoch != self.epoch
            || headers.get("origin").is_some_and(|s| s != origin)
            || headers
                .get("sec-fetch-site")
                .is_some_and(|s| s != "same-origin" && s != "none")
        {
            return false;
        }
        let cookies: Vec<_> = headers
            .get("cookie")
            .into_iter()
            .flat_map(|s| s.split(';'))
            .filter_map(|s| s.trim().split_once('='))
            .filter(|(name, _)| *name == COOKIE_NAME)
            .collect();
        if cookies.len() != 1 || cookies[0].1 != self.token {
            return false;
        }
        method == "GET"
            || (method == "POST"
                && headers.get("origin").is_some_and(|s| s == origin)
                && headers.get("x-interface-csrf") == Some(&self.csrf)
                && headers
                    .get("content-type")
                    .is_some_and(|s| s == "application/json"))
    }
}
