//! operational behaviour of the real binary: no internet, no privileged ports

// each test file uses part of these
#[allow(dead_code)]
mod common;
#[allow(dead_code)]
mod mock;

use common::{command, free_port, serial, visit, Running, BIN};
use mock::mock_api;
use std::{thread, time::Duration};

#[test]
fn survives_a_closed_stdout() {
    let _serial = serial();
    let port = free_port();
    let mut t = Running::start(command(BIN).env("TARPIT_PORT", port.to_string()));
    t.close_stdout();
    // every visit logs a line, and the first one written to the closed pipe used to abort the process
    for _ in 0..3 {
        visit(port);
        thread::sleep(Duration::from_millis(50));
    }
    assert!(t.child.try_wait().unwrap().is_none(), "died");
}

#[test]
fn warns_when_reporting_on_a_port_browsers_can_reach() {
    let _serial = serial();
    let warned = |dry: &str, host_port: Option<&str>, allow: Option<&str>| {
        let port = free_port();
        let mut c = command(BIN);
        c.env("TARPIT_PORT", port.to_string())
            .env("DRY_RUN", dry)
            .env("WEBHOOK_URL", "http://127.0.0.1:1/");
        if let Some(p) = host_port {
            c.env("HOST_PORT", p);
        }
        if let Some(a) = allow {
            c.env("ALLOW_NON_22_REPORTING", a);
        }
        Running::start(&mut c).startup.clone()
    };
    assert!(
        warned("0", None, None).contains("reporting disabled"),
        "bound port is not 22"
    );
    assert!(warned("0", Some("2222"), None).contains("reporting disabled"));
    assert!(warned("0", Some("2222"), Some("1")).contains("ALLOW_NON_22_REPORTING=1"));
    assert!(!warned("0", Some("22"), None).contains("warning: reporting"));
    assert!(!warned("0", Some("127.0.0.1:22"), None).contains("warning: reporting"));
    assert!(!warned("1", None, None).contains("warning: reporting"));
}

#[test]
fn a_token_check_that_gets_redirected_is_not_ok() {
    let _serial = serial();
    let (base, _) = mock_api("302 Found", "Location: http://127.0.0.1:1/\r\n", "{}");
    let port = free_port();
    let t = Running::start(
        command(BIN)
            .env("TARPIT_PORT", port.to_string())
            .env("DRY_RUN", "0")
            .env("ALLOW_NON_22_REPORTING", "1")
            .env("API_TOKEN", "tok")
            .env("ABUSEIPDB_URL", base),
    );
    assert!(t.startup.contains("returned HTTP 302"), "{}", t.startup);
    assert!(!t.startup.contains("token ok"), "{}", t.startup);
}

#[cfg(target_os = "linux")]
#[test]
fn healthcheck_tells_listening_from_not() {
    let _serial = serial();
    let port = free_port();
    let _t = Running::start(command(BIN).env("TARPIT_PORT", port.to_string()));
    let check = |p: u16| {
        command(BIN)
            .env("TARPIT_PORT", p.to_string())
            .arg("--healthcheck")
            .status()
            .unwrap()
            .code()
    };
    assert_eq!(check(port), Some(0));
    assert_eq!(check(free_port()), Some(1));
}

/// the commands an operator reaches for: they must answer without a port, a token or a network
#[test]
fn version_help_and_status_answer_without_running() {
    let _serial = serial();
    let run = |args: &[&str], env: &[(&str, &str)]| {
        let mut c = command(BIN);
        c.args(args);
        for (k, v) in env {
            c.env(k, v);
        }
        let o = c.output().unwrap();
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
        )
    };

    let (code, out) = run(&["--version"], &[]);
    assert_eq!(code, Some(0));
    assert_eq!(
        out.trim(),
        format!("endlessh-reporter {}", env!("CARGO_PKG_VERSION"))
    );

    let (code, out) = run(&["version"], &[]);
    assert_eq!(code, Some(0), "the bare word works too: {out}");

    let (code, out) = run(&["help"], &[]);
    assert_eq!(code, Some(0));
    for word in [
        "status",
        "--version",
        "--healthcheck",
        "environment variables",
    ] {
        assert!(out.contains(word), "help does not mention {word}: {out}");
    }

    // status never binds: a busy port would fail a real start, and no token check may run
    let port = free_port();
    let (code, out) = run(
        &["status"],
        &[
            ("TARPIT_PORT", &port.to_string()),
            ("DRY_RUN", "0"),
            ("API_TOKEN", "tok"),
            ("ABUSEIPDB_URL", "http://127.0.0.1:1/"),
            ("DEDUPE_SECONDS", "120"),
            ("ALLOWLIST", "203.0.113.7, 10.0.0.0/8"),
        ],
    );
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains(&format!("port: {port}")), "{out}");
    assert!(out.contains("dedupe: 120 s"), "{out}");
    assert!(out.contains("allowlist: 2 entries"), "{out}");
    assert!(out.contains("sinks: abuseipdb"), "{out}");
    assert!(out.contains("api token: set"), "{out}");
}

#[test]
fn webhook_url_loads_from_file_or_credential_and_rejects_bad_auth() {
    let _serial = serial();
    let dir = std::env::temp_dir().join(format!("binary-webhook-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let secret_file = dir.join("hook");
    std::fs::write(&secret_file, "https://example.com/hook\n").unwrap();

    let status = |env: &[(&str, &str)]| {
        let mut c = command(BIN);
        c.arg("status");
        for (k, v) in env {
            c.env(k, v);
        }
        c.output().unwrap()
    };
    let file = status(&[
        ("DRY_RUN", "0"),
        ("WEBHOOK_URL_FILE", secret_file.to_str().unwrap()),
    ]);
    assert!(file.status.success(), "{file:?}");
    assert!(
        String::from_utf8_lossy(&file.stdout).contains("webhook url: set"),
        "{}",
        String::from_utf8_lossy(&file.stdout)
    );

    std::fs::rename(&secret_file, dir.join("webhook_url")).unwrap();
    let creds = status(&[
        ("DRY_RUN", "0"),
        ("CREDENTIALS_DIRECTORY", dir.to_str().unwrap()),
    ]);
    assert!(creds.status.success(), "{creds:?}");
    assert!(
        String::from_utf8_lossy(&creds.stdout).contains("webhook url: set"),
        "{}",
        String::from_utf8_lossy(&creds.stdout)
    );

    let bad = status(&[
        ("DRY_RUN", "0"),
        ("WEBHOOK_URL", "https://example.com/hook"),
        ("WEBHOOK_AUTH", "Bearer a\r\nX-Injected: y"),
    ]);
    assert_eq!(bad.status.code(), Some(78));
    assert!(
        String::from_utf8_lossy(&bad.stderr).contains("WEBHOOK_AUTH"),
        "{}",
        String::from_utf8_lossy(&bad.stderr)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_unknown_argument_is_ignored_but_named() {
    let _serial = serial();
    let port = free_port();
    let t = Running::start(
        command(BIN)
            .env("TARPIT_PORT", port.to_string())
            .arg("--versoin"),
    );
    assert!(
        t.startup.contains("unknown argument '--versoin'"),
        "{}",
        t.startup
    );
    assert!(
        t.startup.contains("starting tarpit"),
        "still starts: {}",
        t.startup
    );
}
