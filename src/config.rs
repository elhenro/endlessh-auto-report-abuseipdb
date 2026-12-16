use crate::{
    env::{flag, num, range, secret, var},
    ip::AllowList,
    legacy::{EndlesshArgs, Family},
    sinks::check_url,
};
use std::{path::PathBuf, str::FromStr, time::Duration};

pub struct Config {
    pub port: u16,
    pub family: Option<Family>,
    pub delay: Duration,
    pub max_clients: usize,
    pub max_per_ip: usize,
    pub max_line: usize,
    pub dedupe: Duration,
    pub http_timeout: Duration,
    pub dry_run: bool,
    pub report_all: bool,
    pub categories: String,
    pub allowlist: AllowList,
    pub reported_file: Option<PathBuf>,
    pub events_dir: Option<PathBuf>,
    pub events_retention_days: u32,
    pub events_max_bytes: u64,
    pub reported_max_bytes: u64,
    pub public_port: Option<u16>,
    pub allow_non_22_reporting: bool,
    pub abuseipdb_url: String,
    pub api_token: Option<String>,
    pub webhook_url: Option<String>,
    pub webhook_auth: Option<String>,
}

const ENDLESSH_MAX: u32 = i32::MAX as u32;

/// 18 brute force, 22 SSH
pub const DEFAULT_CATEGORIES: &str = "18,22";

pub fn check_categories(c: &str) -> Result<(), String> {
    let ok = !c.is_empty()
        && c.split(',')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if ok {
        Ok(())
    } else {
        Err("CATEGORIES must look like 14,22".into())
    }
}

fn setting<T: FromStr>(name: &str, flag: Option<T>, default: T) -> Result<T, String> {
    flag.map_or_else(|| num(name, default), Ok)
}

/// header values from env or files must stay one line: ureq writes them verbatim
fn header_value(name: &str, v: Option<String>) -> Result<Option<String>, String> {
    if let Some(s) = &v {
        if s.bytes().any(|b| b.is_ascii_control()) {
            return Err(format!(
                "{name} must be a single line without control characters"
            ));
        }
    }
    Ok(v)
}

/// a call blocks all reporting while it runs: 0 means no limit, so cap it like HTTP_TIMEOUT
fn http_timeout() -> Result<u64, String> {
    if var("HTTP_TIMEOUT").is_some() {
        return range("HTTP_TIMEOUT", num("HTTP_TIMEOUT", 10u64)?, 1, 120);
    }
    Ok(match num("CURL_TIMEOUT", 10u64)? {
        0 => 120,
        n => n.min(120),
    })
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let dry_run = flag("DRY_RUN")?;
        let categories = var("CATEGORIES").unwrap_or_else(|| DEFAULT_CATEGORIES.into());
        check_categories(&categories)?;
        let abuseipdb_url =
            var("ABUSEIPDB_URL").unwrap_or_else(|| "https://api.abuseipdb.com/api/v2".into());
        check_url("ABUSEIPDB_URL", &abuseipdb_url)?;
        // a dry run sends nothing, so a missing key or url file is no reason to stop
        let webhook_url = if dry_run {
            var("WEBHOOK_URL")
        } else {
            secret("WEBHOOK_URL", false)?
        };
        if let Some(u) = &webhook_url {
            check_url("WEBHOOK_URL", u)?;
        }
        let args = EndlesshArgs::parse(&var("ENDLESSH_ARGS").unwrap_or_default())?;
        let api_token = if dry_run {
            None
        } else {
            header_value(
                "API_TOKEN",
                secret("API_TOKEN", true)?.filter(|t| t != "replace-me-with-abuseipdb-token"),
            )?
        };
        let webhook_auth = if webhook_url.is_some() && !dry_run {
            header_value("WEBHOOK_AUTH", secret("WEBHOOK_AUTH", false)?)?
        } else {
            None
        };
        Ok(Self {
            port: range(
                "TARPIT_PORT",
                setting("TARPIT_PORT", args.port, 2222u16)?,
                1,
                65535,
            )?,
            family: args.family,
            delay: Duration::from_millis(range(
                "TARPIT_DELAY_MS",
                setting("TARPIT_DELAY_MS", args.delay_ms, 10_000u64)?,
                1,
                ENDLESSH_MAX.into(),
            )?),
            max_clients: range(
                "TARPIT_MAX_CLIENTS",
                setting("TARPIT_MAX_CLIENTS", args.max_clients, 4096usize)?,
                1,
                ENDLESSH_MAX as usize,
            )?,
            max_per_ip: range(
                "TARPIT_MAX_PER_IP",
                num("TARPIT_MAX_PER_IP", 32usize)?,
                1,
                1_000_000,
            )?,
            max_line: range(
                "TARPIT_MAX_LINE",
                setting("TARPIT_MAX_LINE", args.max_line, 32usize)?,
                3,
                255,
            )?,
            dedupe: Duration::from_secs(num("DEDUPE_SECONDS", 900u64)?),
            http_timeout: Duration::from_secs(http_timeout()?),
            dry_run,
            report_all: flag("REPORT_ALL_CONNECTIONS")?,
            categories,
            allowlist: AllowList::parse(&var("ALLOWLIST").unwrap_or_default())?,
            reported_file: var("REPORTED_FILE").map(PathBuf::from),
            events_dir: var("EVENTS_DIR").map(PathBuf::from),
            events_retention_days: range(
                "EVENTS_RETENTION_DAYS",
                num("EVENTS_RETENTION_DAYS", 30u32)?,
                1,
                3650,
            )?,
            events_max_bytes: range(
                "EVENTS_MAX_DAILY_MB",
                num("EVENTS_MAX_DAILY_MB", 100u64)?,
                1,
                1_000_000,
            )? * 1024
                * 1024,
            // the audit file rotates instead of growing forever; 10 MB is years of reports
            reported_max_bytes: range(
                "REPORTED_MAX_MB",
                num("REPORTED_MAX_MB", 10u64)?,
                1,
                1_000_000,
            )? * 1024
                * 1024,
            // compose also allows 127.0.0.1:22 here; only used for port safety, so junk is no error
            public_port: var("HOST_PORT").and_then(|v| v.rsplit(':').next()?.parse().ok()),
            allow_non_22_reporting: flag("ALLOW_NON_22_REPORTING")?,
            abuseipdb_url,
            api_token,
            webhook_auth,
            webhook_url,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_values_reject_controls() {
        assert!(header_value("X", Some("Bearer abc".into())).is_ok());
        assert!(header_value("X", Some("Bearer a\r\nX: y".into())).is_err());
        assert!(header_value("X", Some("a\0b".into())).is_err());
    }

    #[test]
    fn categories() {
        for ok in ["14", "14,22", "1,2,3"] {
            assert!(check_categories(ok).is_ok(), "{ok}");
        }
        for bad in ["", ",", "14,", ",14", "14;22", "a", "14, 22"] {
            assert!(check_categories(bad).is_err(), "{bad}");
        }
    }
}
