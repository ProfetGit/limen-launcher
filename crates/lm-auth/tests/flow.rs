use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lm_auth::{Auth, Endpoints, Error, KeyringStore, MemoryStore, TokenStore};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const MS_ACCESS: &str = "ms-access-SECRET";
const MS_REFRESH: &str = "ms-refresh-SECRET";
const MS_REFRESH_2: &str = "ms-refresh-ROTATED";
const DEVICE: &str = "device-code-SECRET";
const MC_TOKEN: &str = "mc-access-SECRET";

#[derive(Clone, Debug)]
struct Seen {
    key: String,
    auth: Option<String>,
    body: String,
}

struct Mock {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Mock {
    async fn start(routes: Vec<(&str, Vec<(u16, String)>)>) -> Mock {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let table: HashMap<String, Vec<(u16, String)>> =
            routes.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        let table = Arc::new(Mutex::new(table));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let table = table.clone();
                let seen = seen2.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let (head_end, len) = loop {
                        let n = sock.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                            let len = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                                .unwrap_or(0);
                            break (pos + 4, len);
                        }
                    };
                    while buf.len() < head_end + len {
                        let n = sock.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                    let mut first = head.lines().next().unwrap_or("").split_whitespace();
                    let key = format!("{} {}", first.next().unwrap_or(""), first.next().unwrap_or(""));
                    let auth = head
                        .lines()
                        .find_map(|l| l.to_lowercase().starts_with("authorization:").then(|| l[14..].trim().to_string()));
                    let body = String::from_utf8_lossy(&buf[head_end..head_end + len]).to_string();
                    seen.lock().unwrap().push(Seen { key: key.clone(), auth, body });
                    let (status, payload) = {
                        let mut t = table.lock().unwrap();
                        match t.get_mut(&key) {
                            Some(q) if q.len() > 1 => q.remove(0),
                            Some(q) if q.len() == 1 => q[0].clone(),
                            _ => (404, "{}".to_string()),
                        }
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                        payload.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        Mock { base, seen }
    }

    fn endpoints(&self) -> Endpoints {
        Endpoints {
            microsoft: self.base.clone(),
            xbox_user: self.base.clone(),
            xsts: self.base.clone(),
            minecraft: self.base.clone(),
        }
    }

    fn count(&self, key: &str) -> usize {
        self.seen.lock().unwrap().iter().filter(|s| s.key == key).count()
    }

    fn last(&self, key: &str) -> Seen {
        self.seen.lock().unwrap().iter().rev().find(|s| s.key == key).cloned().unwrap()
    }
}

fn js(v: serde_json::Value) -> String {
    v.to_string()
}

fn device_reply() -> (u16, String) {
    (200, js(serde_json::json!({
        "device_code": DEVICE, "user_code": "ABCD1234",
        "verification_uri": "https://www.microsoft.com/link",
        "expires_in": 900, "interval": 1, "message": "go"
    })))
}

fn token_ok() -> (u16, String) {
    (200, js(serde_json::json!({
        "access_token": MS_ACCESS, "refresh_token": MS_REFRESH, "expires_in": 3599, "token_type": "Bearer"
    })))
}

fn token_err(e: &str) -> (u16, String) {
    (400, js(serde_json::json!({ "error": e })))
}

fn xbl_ok() -> (u16, String) {
    (200, js(serde_json::json!({
        "Token": "xbl-token", "DisplayClaims": { "xui": [ { "uhs": "uhs123" } ] }
    })))
}

fn xsts_ok() -> (u16, String) {
    (200, js(serde_json::json!({
        "Token": "xsts-token", "DisplayClaims": { "xui": [ { "uhs": "uhs123" } ] }
    })))
}

fn mc_ok() -> (u16, String) {
    (200, js(serde_json::json!({ "access_token": MC_TOKEN, "expires_in": 86400, "token_type": "Bearer" })))
}

fn owned() -> (u16, String) {
    (200, js(serde_json::json!({ "items": [ { "name": "game_minecraft", "signature": "x" } ] })))
}

fn profile() -> (u16, String) {
    (200, js(serde_json::json!({ "id": "069a79f444e94726a5befca90e38aaf5", "name": "Notch" })))
}

fn chain_routes(token: Vec<(u16, String)>) -> Vec<(&'static str, Vec<(u16, String)>)> {
    vec![
        ("POST /oauth2/v2.0/devicecode", vec![device_reply()]),
        ("POST /oauth2/v2.0/token", token),
        ("POST /user/authenticate", vec![xbl_ok()]),
        ("POST /xsts/authorize", vec![xsts_ok()]),
        ("POST /authentication/login_with_xbox", vec![mc_ok()]),
        ("GET /entitlements/mcstore", vec![owned()]),
        ("GET /minecraft/profile", vec![profile()]),
    ]
}

struct Shared(Arc<MemoryStore>);

impl TokenStore for Shared {
    fn load(&self) -> Result<Option<String>, Error> {
        self.0.load()
    }
    fn save(&self, t: &str) -> Result<(), Error> {
        self.0.save(t)
    }
    fn clear(&self) -> Result<(), Error> {
        self.0.clear()
    }
}

fn auth_for(mock: &Mock) -> (Auth, Arc<MemoryStore>) {
    let store = Arc::new(MemoryStore::new());
    let auth = Auth::with("client-id", mock.endpoints(), Box::new(Shared(store.clone())))
        .unwrap()
        .poll_unit(Duration::from_millis(20));
    (auth, store)
}

async fn run_finish(mock: &Mock) -> Result<lm_auth::Signed, Error> {
    let (auth, _) = auth_for(mock);
    let code = auth.begin().await.unwrap();
    auth.finish(&code).await
}

#[tokio::test]
async fn happy_path_with_pending_and_slow_down() {
    let mock = Mock::start(chain_routes(vec![
        token_err("authorization_pending"),
        token_err("slow_down"),
        token_ok(),
    ]))
    .await;
    let (auth, store) = auth_for(&mock);
    let started = std::time::Instant::now();
    let code = auth.begin().await.unwrap();
    assert_eq!(code.user_code, "ABCD1234");
    assert_eq!(code.interval, 1);
    let signed = auth.finish(&code).await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(signed.account.name, "Notch");
    assert_eq!(signed.account.uuid, "069a79f444e94726a5befca90e38aaf5");
    assert_eq!(signed.access_token, MC_TOKEN);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let expected = now + 86_400_000 - 60_000;
    assert!((signed.expires_at_ms - expected).abs() < 5_000);
    assert_eq!(store.load().unwrap().as_deref(), Some(MS_REFRESH));
    assert_eq!(mock.count("POST /oauth2/v2.0/token"), 3);

    let dc = mock.last("POST /oauth2/v2.0/devicecode").body;
    assert!(dc.contains("client_id=client-id") && dc.contains("XboxLive.signin"));
    let tok = mock.last("POST /oauth2/v2.0/token").body;
    assert!(tok.contains("device_code") && tok.contains(DEVICE));
    let xbl: serde_json::Value = serde_json::from_str(&mock.last("POST /user/authenticate").body).unwrap();
    assert_eq!(xbl["Properties"]["RpsTicket"], format!("d={MS_ACCESS}"));
    assert_eq!(xbl["RelyingParty"], "http://auth.xboxlive.com");
    let xsts: serde_json::Value = serde_json::from_str(&mock.last("POST /xsts/authorize").body).unwrap();
    assert_eq!(xsts["Properties"]["UserTokens"][0], "xbl-token");
    assert_eq!(xsts["RelyingParty"], "rp://api.minecraftservices.com/");
    let mc: serde_json::Value = serde_json::from_str(&mock.last("POST /authentication/login_with_xbox").body).unwrap();
    assert_eq!(mc["identityToken"], "XBL3.0 x=uhs123;xsts-token");
    assert_eq!(mock.last("GET /minecraft/profile").auth.as_deref(), Some(&*format!("Bearer {MC_TOKEN}")));
}

#[tokio::test]
async fn restore_rotates_and_saves_token() {
    let mut routes = chain_routes(vec![(200, js(serde_json::json!({
        "access_token": MS_ACCESS, "refresh_token": MS_REFRESH_2, "expires_in": 3599
    })))]);
    routes.retain(|(k, _)| *k != "POST /oauth2/v2.0/devicecode");
    let mock = Mock::start(routes).await;
    let (auth, store) = auth_for(&mock);
    store.save("old-refresh").unwrap();
    let signed = auth.restore().await.unwrap().unwrap();
    assert_eq!(signed.account.name, "Notch");
    assert_eq!(store.load().unwrap().as_deref(), Some(MS_REFRESH_2));
    let body = mock.last("POST /oauth2/v2.0/token").body;
    assert!(body.contains("grant_type=refresh_token") && body.contains("old-refresh") && body.contains("scope="));
}

#[tokio::test]
async fn restore_with_nothing_stored_is_none() {
    let mock = Mock::start(vec![]).await;
    let (auth, _) = auth_for(&mock);
    assert!(auth.restore().await.unwrap().is_none());
    assert_eq!(mock.count("POST /oauth2/v2.0/token"), 0);
}

#[tokio::test]
async fn restore_invalid_grant_clears_store() {
    let mock = Mock::start(chain_routes(vec![token_err("invalid_grant")])).await;
    let (auth, store) = auth_for(&mock);
    store.save("stale").unwrap();
    assert!(auth.restore().await.unwrap().is_none());
    assert!(store.load().unwrap().is_none());
}

#[tokio::test]
async fn sign_out_clears_store() {
    let mock = Mock::start(vec![]).await;
    let (auth, store) = auth_for(&mock);
    store.save("x").unwrap();
    auth.sign_out().unwrap();
    assert!(store.load().unwrap().is_none());
}

#[tokio::test]
async fn declined_is_denied() {
    let mock = Mock::start(chain_routes(vec![token_err("authorization_declined")])).await;
    assert!(matches!(run_finish(&mock).await, Err(Error::Denied)));
}

#[tokio::test]
async fn expired_token_is_expired() {
    let mock = Mock::start(chain_routes(vec![token_err("expired_token")])).await;
    assert!(matches!(run_finish(&mock).await, Err(Error::Expired)));
}

#[tokio::test]
async fn local_deadline_is_expired() {
    let mut routes = chain_routes(vec![token_err("authorization_pending")]);
    routes[0] = ("POST /oauth2/v2.0/devicecode", vec![(200, js(serde_json::json!({
        "device_code": DEVICE, "user_code": "A", "verification_uri": "u", "expires_in": 3, "interval": 1
    })))]);
    let mock = Mock::start(routes).await;
    assert!(matches!(run_finish(&mock).await, Err(Error::Expired)));
}

#[tokio::test]
async fn xerr_codes_map_to_reasons() {
    let cases = [
        (2148916233u64, "no Xbox profile"),
        (2148916235, "not available in the country"),
        (2148916236, "adult verification"),
        (2148916237, "adult verification"),
        (2148916238, "child account"),
    ];
    for (code, needle) in cases {
        let mut routes = chain_routes(vec![token_ok()]);
        for r in routes.iter_mut() {
            if r.0 == "POST /xsts/authorize" {
                r.1 = vec![(401, js(serde_json::json!({ "Identity": "0", "XErr": code, "Message": "", "Redirect": "https://x" })))];
            }
        }
        let mock = Mock::start(routes).await;
        match run_finish(&mock).await {
            Err(Error::Xbox(reason)) => assert!(reason.contains(needle), "{code}: {reason}"),
            other => panic!("{code}: {other:?}"),
        }
    }
}

#[tokio::test]
async fn forbidden_login_is_not_approved() {
    let mut routes = chain_routes(vec![token_ok()]);
    for r in routes.iter_mut() {
        if r.0 == "POST /authentication/login_with_xbox" {
            r.1 = vec![(403, "{}".into())];
        }
    }
    let mock = Mock::start(routes).await;
    assert!(matches!(run_finish(&mock).await, Err(Error::NotApproved)));
}

#[tokio::test]
async fn no_entitlements_is_no_minecraft() {
    let mut routes = chain_routes(vec![token_ok()]);
    for r in routes.iter_mut() {
        if r.0 == "GET /entitlements/mcstore" {
            r.1 = vec![(200, js(serde_json::json!({ "items": [] })))];
        }
    }
    let mock = Mock::start(routes).await;
    assert!(matches!(run_finish(&mock).await, Err(Error::NoMinecraft)));
}

#[tokio::test]
async fn profile_404_is_no_minecraft() {
    let mut routes = chain_routes(vec![token_ok()]);
    for r in routes.iter_mut() {
        if r.0 == "GET /minecraft/profile" {
            r.1 = vec![(404, js(serde_json::json!({ "error": "NOT_FOUND" })))];
        }
    }
    let mock = Mock::start(routes).await;
    assert!(matches!(run_finish(&mock).await, Err(Error::NoMinecraft)));
}

#[tokio::test]
async fn garbage_reply_is_decode_error_not_panic() {
    let mut routes = chain_routes(vec![token_ok()]);
    routes[0] = ("POST /oauth2/v2.0/devicecode", vec![(200, "not json".into())]);
    let mock = Mock::start(routes).await;
    let (auth, _) = auth_for(&mock);
    assert!(matches!(auth.begin().await, Err(Error::Decode(_))));
}

#[tokio::test]
async fn unreachable_server_is_http_error() {
    let ep = Endpoints {
        microsoft: "http://127.0.0.1:1".into(),
        xbox_user: "http://127.0.0.1:1".into(),
        xsts: "http://127.0.0.1:1".into(),
        minecraft: "http://127.0.0.1:1".into(),
    };
    let auth = Auth::with("c", ep, Box::new(MemoryStore::new())).unwrap();
    assert!(matches!(auth.begin().await, Err(Error::Http(_))));
}

#[tokio::test]
async fn debug_and_display_never_leak_secrets() {
    let mock = Mock::start(chain_routes(vec![token_ok()])).await;
    let (auth, _) = auth_for(&mock);
    let code = auth.begin().await.unwrap();
    let dbg = format!("{code:?}");
    assert!(!dbg.contains(DEVICE) && dbg.contains("ABCD1234"));
    let signed = auth.finish(&code).await.unwrap();
    let dbg = format!("{signed:?}");
    assert!(!dbg.contains(MC_TOKEN) && dbg.contains("Notch"));

    let errors = [
        Error::NotApproved,
        Error::NoMinecraft,
        Error::Xbox("reason".into()),
        Error::Denied,
        Error::Expired,
        Error::Http("x".into()),
        Error::Storage("x".into()),
        Error::Decode("x".into()),
    ];
    for e in errors {
        let text = format!("{e} {e:?}");
        for secret in [DEVICE, MS_ACCESS, MS_REFRESH, MC_TOKEN] {
            assert!(!text.contains(secret));
        }
    }
}

#[test]
#[ignore]
fn keyring_round_trip() {
    let store = KeyringStore::with_names("limen-test-throwaway", "lm-auth-roundtrip-test");
    let _ = store.clear();
    assert!(store.load().unwrap().is_none());
    store.save("throwaway-value-123").unwrap();
    assert_eq!(store.load().unwrap().as_deref(), Some("throwaway-value-123"));
    store.save("second-value").unwrap();
    assert_eq!(store.load().unwrap().as_deref(), Some("second-value"));
    store.clear().unwrap();
    assert!(store.load().unwrap().is_none());
}
