//! Proves in the local Firestore emulator that the Pokoin rules deny every
//! cross-user and unauthenticated read of users, balances, ledger_entries,
//! wallet_activity and orders, including collection-group queries.
//!
//! Env:
//! - `FIRESTORE_EMULATOR_HOST` (`127.0.0.1:<port>` or `localhost:<port>`);
//!   unset skips the test.
//! - `FIRESTORE_RULES_FILE`, default `../../firestore.rules` from this crate.
//! - `FIRESTORE_RULES_EXPECT_POSITIVE`, default `1`; `0` reports failing
//!   positive controls (e.g. under a deny-all file) without failing the test.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Value};

const PROJECT: &str = "demo-pokoin-rules";

fn emulator_host() -> Option<String> {
    let host = std::env::var("FIRESTORE_EMULATOR_HOST").ok()?;
    let host = host.trim().to_string();
    let port = host
        .strip_prefix("127.0.0.1:")
        .or_else(|| host.strip_prefix("localhost:"));
    match port.map(str::parse::<u16>) {
        Some(Ok(p)) if p > 0 => Some(host),
        _ => panic!(
            "refusing to run: FIRESTORE_EMULATOR_HOST={host:?} is not 127.0.0.1:<port> or localhost:<port>"
        ),
    }
}

fn rules_path() -> PathBuf {
    match std::env::var("FIRESTORE_RULES_FILE") {
        Ok(p) if !p.is_empty() => PathBuf::from(p),
        _ => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../firestore.rules"),
    }
}

/// An unsigned (`alg: none`) Firebase ID token, accepted only by the emulator.
fn emulator_token(uid: &str) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before epoch")
        .as_secs();
    let header = json!({"alg": "none", "typ": "JWT"});
    let payload = json!({
        "iss": format!("https://securetoken.google.com/{PROJECT}"),
        "aud": PROJECT,
        "sub": uid,
        "user_id": uid,
        "auth_time": now,
        "iat": now,
        "exp": now + 3600,
        "email": format!("{uid}@example.test"),
        "email_verified": true,
        "firebase": {"sign_in_provider": "password"},
    });
    format!(
        "{}.{}.",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(payload.to_string())
    )
}

struct Emulator {
    host: String,
    agent: ureq::Agent,
}

impl Emulator {
    fn new(host: String) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(20))
            .build();
        Self { host, agent }
    }

    fn docs_url(&self, path: &str) -> String {
        format!(
            "http://{}/v1/projects/{PROJECT}/databases/(default)/documents{path}",
            self.host
        )
    }

    /// Returns (HTTP status, body); status 0 means a transport error.
    fn call(
        &self,
        method: &str,
        url: &str,
        bearer: Option<&str>,
        body: Option<&Value>,
    ) -> (u16, String) {
        let mut req = self.agent.request(method, url);
        if let Some(token) = bearer {
            req = req.set("Authorization", &format!("Bearer {token}"));
        }
        let result = match body {
            Some(b) => req
                .set("Content-Type", "application/json")
                .send_string(&b.to_string()),
            None => req.call(),
        };
        match result {
            Ok(resp) => (resp.status(), resp.into_string().unwrap_or_default()),
            Err(ureq::Error::Status(code, resp)) => (code, resp.into_string().unwrap_or_default()),
            Err(e) => (0, format!("transport error: {e}")),
        }
    }

    fn clear(&self) {
        let url = format!(
            "http://{}/emulator/v1/projects/{PROJECT}/databases/(default)/documents",
            self.host
        );
        let (code, body) = self.call("DELETE", &url, None, None);
        assert_eq!(code, 200, "clearing emulator data failed: {body}");
    }

    fn load_rules(&self, rules: &str) {
        let url = format!(
            "http://{}/emulator/v1/projects/{PROJECT}:securityRules",
            self.host
        );
        let body = json!({"rules": {"files": [{"content": rules}]}});
        let (code, resp) = self.call("PUT", &url, None, Some(&body));
        assert_eq!(code, 200, "loading rules into the emulator failed: {resp}");
    }

    fn seed(&self, path: &str, fields: Value) {
        let url = self.docs_url(&format!("/{path}"));
        let (code, resp) = self.call(
            "PATCH",
            &url,
            Some("owner"),
            Some(&json!({"fields": fields})),
        );
        assert_eq!(code, 200, "seeding {path} failed: {resp}");
    }
}

/// Clears emulator data when the test ends, also on panic.
struct ClearOnDrop<'a>(&'a Emulator);

impl Drop for ClearOnDrop<'_> {
    fn drop(&mut self) {
        let url = format!(
            "http://{}/emulator/v1/projects/{PROJECT}/databases/(default)/documents",
            self.0.host
        );
        let _ = self.0.call("DELETE", &url, None, None);
    }
}

fn s(v: &str) -> Value {
    json!({"stringValue": v})
}

fn i(v: i64) -> Value {
    json!({"integerValue": v.to_string()})
}

fn ts() -> Value {
    json!({"timestampValue": "2026-12-01T12:00:00Z"})
}

fn arr(items: &[&str]) -> Value {
    json!({"arrayValue": {"values": items.iter().map(|v| s(v)).collect::<Vec<_>>()}})
}

fn seed_all(emu: &Emulator) {
    for uid in ["uA", "uB", "uS"] {
        emu.seed(
            &format!("users/{uid}"),
            json!({
                "email": s(&format!("{uid}@example.test")),
                "displayName": s(&format!("User {uid}")),
                "username": s(&format!("user_{}", uid.to_lowercase())),
                "createdAt": ts(),
            }),
        );
    }
    for (uid, pkn) in [("uA", 100), ("uB", 250)] {
        emu.seed(
            &format!("balances/{uid}"),
            json!({"availablePkn": i(pkn), "lockedPkn": i(0), "updatedAt": ts()}),
        );
    }
    for (id, uid) in [("eA", "uA"), ("eB", "uB")] {
        emu.seed(
            &format!("ledger_entries/{id}"),
            json!({"uid": s(uid), "type": s("purchase"), "amountPkn": i(-10), "createdAt": ts()}),
        );
    }
    for (id, uid) in [("wA", "uA"), ("wB", "uB")] {
        emu.seed(
            &format!("wallet_activity/{id}"),
            json!({
                "uid": s(uid),
                "title": s("Sent PKN"),
                "detail": s("10 PKN"),
                "kind": s("outbound"),
                "createdAt": ts(),
            }),
        );
    }
    for (id, uid, seller) in [("oA", "uA", "uS"), ("oB", "uB", "uS2")] {
        emu.seed(
            &format!("orders/{id}"),
            json!({
                "uid": s(uid),
                "buyerUid": s(uid),
                "buyerEmail": s(&format!("{uid}@example.test")),
                "sellerUids": arr(&[seller]),
                "totalPkn": i(42),
                "status": s("paid"),
                "source": s("marketplace_checkout"),
                "createdAt": ts(),
            }),
        );
    }
}

#[derive(Clone, Copy)]
enum Op {
    Eq,
    ArrayContains,
}

fn structured_query(
    collection: &str,
    all_descendants: bool,
    filter: Option<(&str, Op, &str)>,
) -> Value {
    let mut q = json!({"from": [{"collectionId": collection}]});
    if all_descendants {
        q["from"][0]["allDescendants"] = json!(true);
    }
    if let Some((field, op, value)) = filter {
        let op = match op {
            Op::Eq => "EQUAL",
            Op::ArrayContains => "ARRAY_CONTAINS",
        };
        q["where"] = json!({"fieldFilter": {
            "field": {"fieldPath": field},
            "op": op,
            "value": s(value),
        }});
    }
    json!({"structuredQuery": q})
}

enum Read {
    Get(String),
    List(String),
    Query(String, Option<(&'static str, Op, &'static str)>),
    /// Collection-group query (`allDescendants: true`) from the database root.
    GroupQuery(String, Option<(&'static str, Op, &'static str)>),
}

fn describe_filter(filter: &Option<(&'static str, Op, &'static str)>) -> String {
    match filter {
        None => " (no filter)".into(),
        Some((f, Op::Eq, v)) => format!(" where {f} == {v}"),
        Some((f, Op::ArrayContains, v)) => format!(" where {f} array-contains {v}"),
    }
}

impl Read {
    fn describe(&self) -> String {
        match self {
            Read::Get(p) => format!("get {p}"),
            Read::List(c) => format!("list {c}"),
            Read::Query(c, f) => format!("runQuery {c}{}", describe_filter(f)),
            Read::GroupQuery(c, f) => {
                format!("runQuery collection group {c}{}", describe_filter(f))
            }
        }
    }
}

enum Outcome {
    Denied,
    /// Read succeeded; doc ids returned (for get, the one doc).
    Allowed(Vec<String>),
    Other(u16, String),
}

impl Outcome {
    fn short(&self) -> String {
        match self {
            Outcome::Denied => "denied (403 PERMISSION_DENIED)".into(),
            Outcome::Allowed(ids) => format!("ALLOWED, docs {ids:?}"),
            Outcome::Other(code, body) => {
                let body: String = body.chars().take(200).collect();
                format!("unexpected HTTP {code}: {}", body.replace('\n', " "))
            }
        }
    }
}

fn doc_id(name: &str) -> String {
    name.rsplit('/').next().unwrap_or(name).to_string()
}

fn is_permission_denied(body: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    let status_of = |e: &Value| e["error"]["status"] == "PERMISSION_DENIED";
    match &v {
        Value::Array(items) => items.iter().any(status_of),
        other => status_of(other),
    }
}

fn perform(emu: &Emulator, read: &Read, bearer: Option<&str>) -> Outcome {
    let (code, body) = match read {
        Read::Get(p) => emu.call("GET", &emu.docs_url(&format!("/{p}")), bearer, None),
        Read::List(c) => emu.call("GET", &emu.docs_url(&format!("/{c}")), bearer, None),
        Read::Query(c, f) => emu.call(
            "POST",
            &emu.docs_url(":runQuery"),
            bearer,
            Some(&structured_query(c, false, *f)),
        ),
        Read::GroupQuery(c, f) => emu.call(
            "POST",
            &emu.docs_url(":runQuery"),
            bearer,
            Some(&structured_query(c, true, *f)),
        ),
    };
    if code == 403 && is_permission_denied(&body) {
        return Outcome::Denied;
    }
    if code != 200 {
        return Outcome::Other(code, body);
    }
    let Ok(v) = serde_json::from_str::<Value>(&body) else {
        return Outcome::Other(code, body);
    };
    // A streamed runQuery can carry an error element after a 200 header.
    if let Value::Array(items) = &v {
        if items.iter().any(|e| e.get("error").is_some()) {
            if is_permission_denied(&body) {
                return Outcome::Denied;
            }
            return Outcome::Other(code, body);
        }
    }
    let mut ids: Vec<String> = match (read, &v) {
        (Read::Get(_), _) => v["name"].as_str().map(doc_id).into_iter().collect(),
        (Read::List(_), _) => v["documents"]
            .as_array()
            .map(|d| {
                d.iter()
                    .filter_map(|x| x["name"].as_str().map(doc_id))
                    .collect()
            })
            .unwrap_or_default(),
        (Read::Query(..) | Read::GroupQuery(..), Value::Array(items)) => items
            .iter()
            .filter_map(|x| x["document"]["name"].as_str().map(doc_id))
            .collect(),
        _ => Vec::new(),
    };
    ids.sort();
    Outcome::Allowed(ids)
}

struct CaseResult {
    name: String,
    kind: &'static str,
    pass: bool,
    required: bool,
    observed: String,
}

fn negative_reads() -> Vec<Read> {
    let mut reads: Vec<Read> = [
        "users/uB",
        "balances/uB",
        "ledger_entries/eB",
        "wallet_activity/wB",
        "orders/oB",
    ]
    .iter()
    .map(|p| Read::Get(p.to_string()))
    .collect();
    for c in ["ledger_entries", "wallet_activity", "orders"] {
        reads.push(Read::Query(c.into(), Some(("uid", Op::Eq, "uB"))));
    }
    reads.push(Read::Query(
        "orders".into(),
        Some(("sellerUids", Op::ArrayContains, "uB")),
    ));
    reads.push(Read::Query(
        "orders".into(),
        Some(("buyerUid", Op::Eq, "uB")),
    ));
    for c in [
        "users",
        "balances",
        "ledger_entries",
        "wallet_activity",
        "orders",
    ] {
        reads.push(Read::Query(c.into(), None));
    }
    for c in [
        "users",
        "balances",
        "ledger_entries",
        "wallet_activity",
        "orders",
    ] {
        reads.push(Read::List(c.into()));
    }
    for c in ["orders", "ledger_entries"] {
        reads.push(Read::GroupQuery(c.into(), None));
        reads.push(Read::GroupQuery(c.into(), Some(("uid", Op::Eq, "uB"))));
    }
    reads
}

#[test]
fn cross_user_reads_are_denied() {
    let Some(host) = emulator_host() else {
        println!("skipped: FIRESTORE_EMULATOR_HOST unset");
        return;
    };
    let expect_positive = std::env::var("FIRESTORE_RULES_EXPECT_POSITIVE")
        .map(|v| v.trim() != "0")
        .unwrap_or(true);
    let path = rules_path();
    let rules = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read rules file {}: {e}", path.display()));
    println!("rules file: {}", path.display());
    println!("emulator:   {host} (project {PROJECT})");
    println!("positive controls required: {expect_positive}");

    let emu = Emulator::new(host);
    emu.clear();
    let _cleanup = ClearOnDrop(&emu);
    emu.load_rules(&rules);
    seed_all(&emu);

    let token_a = emulator_token("uA");
    let token_s = emulator_token("uS");
    let mut results = Vec::new();

    for (who, bearer) in [("uA", Some(token_a.as_str())), ("unauthenticated", None)] {
        for read in negative_reads() {
            let outcome = perform(&emu, &read, bearer);
            results.push(CaseResult {
                name: format!("as {who}: {}", read.describe()),
                kind: "must deny",
                pass: matches!(outcome, Outcome::Denied),
                required: true,
                observed: outcome.short(),
            });
        }
    }

    let positives: Vec<(&str, &str, Read, Vec<&str>)> = vec![
        (
            "uA",
            token_a.as_str(),
            Read::Get("users/uA".into()),
            vec!["uA"],
        ),
        (
            "uA",
            token_a.as_str(),
            Read::Get("balances/uA".into()),
            vec!["uA"],
        ),
        (
            "uA",
            token_a.as_str(),
            Read::Get("ledger_entries/eA".into()),
            vec!["eA"],
        ),
        (
            "uA",
            token_a.as_str(),
            Read::Get("orders/oA".into()),
            vec!["oA"],
        ),
        (
            "uA",
            token_a.as_str(),
            Read::Query("ledger_entries".into(), Some(("uid", Op::Eq, "uA"))),
            vec!["eA"],
        ),
        (
            "uA",
            token_a.as_str(),
            Read::Query("orders".into(), Some(("uid", Op::Eq, "uA"))),
            vec!["oA"],
        ),
        (
            "uS",
            token_s.as_str(),
            Read::Query(
                "orders".into(),
                Some(("sellerUids", Op::ArrayContains, "uS")),
            ),
            vec!["oA"],
        ),
    ];
    for (who, token, read, expected) in positives {
        let outcome = perform(&emu, &read, Some(token));
        let pass = match (&outcome, &expected) {
            (Outcome::Allowed(ids), want) => {
                ids.iter().map(String::as_str).eq(want.iter().copied())
            }
            _ => false,
        };
        let mut observed = outcome.short();
        if !pass {
            observed = format!("{observed}; expected ALLOWED, docs {:?}", expected);
        }
        results.push(CaseResult {
            name: format!("as {who}: {}", read.describe()),
            kind: "must allow",
            pass,
            required: expect_positive,
            observed,
        });
    }

    println!();
    println!("| # | case | expectation | result | observed |");
    println!("|---|------|-------------|--------|----------|");
    for (n, r) in results.iter().enumerate() {
        let verdict = match (r.pass, r.required) {
            (true, _) => "PASS",
            (false, true) => "FAIL",
            (false, false) => "FAIL (not required)",
        };
        println!(
            "| {} | {} | {} | {verdict} | {} |",
            n + 1,
            r.name,
            r.kind,
            r.observed
        );
    }

    let failures: Vec<&CaseResult> = results.iter().filter(|r| !r.pass && r.required).collect();
    let soft: Vec<&CaseResult> = results.iter().filter(|r| !r.pass && !r.required).collect();
    println!();
    println!(
        "{} cases, {} passed, {} required failures, {} positive controls failed but not required",
        results.len(),
        results.iter().filter(|r| r.pass).count(),
        failures.len(),
        soft.len()
    );
    if !soft.is_empty() {
        println!("positive controls failing (expected under a deny-all rules file):");
        for r in &soft {
            println!("  - {}: {}", r.name, r.observed);
        }
    }
    if !failures.is_empty() {
        let list: Vec<String> = failures
            .iter()
            .map(|r| format!("  - [{}] {}: {}", r.kind, r.name, r.observed))
            .collect();
        panic!(
            "{} rules guard case(s) failed:\n{}",
            failures.len(),
            list.join("\n")
        );
    }
}
