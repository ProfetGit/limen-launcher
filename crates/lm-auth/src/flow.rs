use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::{Response, StatusCode};
use serde::Deserialize;
use serde_json::json;

use crate::store::{KeyringStore, TokenStore};
use crate::types::{Account, DeviceCode, Endpoints, Signed};
use crate::Error;

const SCOPE: &str = "XboxLive.signin offline_access";
const USER_AGENT: &str = "limen-launcher/0.1.0";
const SAFETY_MARGIN_MS: i64 = 60_000;

#[derive(Clone)]
pub struct Auth {
    client_id: String,
    http: reqwest::Client,
    endpoints: Endpoints,
    store: Arc<dyn TokenStore>,
    poll_unit: Duration,
}

#[derive(Deserialize)]
struct DeviceCodeReply {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    #[serde(default)]
    interval: Option<u64>,
}

#[derive(Deserialize)]
struct TokenReply {
    access_token: Option<String>,
    refresh_token: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct XboxReply {
    #[serde(rename = "Token")]
    token: String,
    #[serde(rename = "DisplayClaims")]
    claims: Option<Claims>,
}

#[derive(Deserialize)]
struct Claims {
    xui: Vec<Xui>,
}

#[derive(Deserialize)]
struct Xui {
    uhs: String,
}

#[derive(Deserialize)]
struct XstsFailure {
    #[serde(rename = "XErr")]
    xerr: Option<u64>,
}

#[derive(Deserialize)]
struct McLogin {
    access_token: String,
    expires_in: i64,
}

#[derive(Deserialize)]
struct Entitlements {
    #[serde(default)]
    items: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Profile {
    id: String,
    name: String,
}

enum Polled {
    Pending,
    SlowDown,
    Done(String, Option<String>),
}

fn http_err(e: reqwest::Error) -> Error {
    Error::Http(e.without_url().to_string())
}

fn decode_err(e: impl std::fmt::Display) -> Error {
    Error::Decode(e.to_string())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn xbox_reason(code: Option<u64>) -> String {
    match code {
        Some(2148916233) => "This Microsoft account has no Xbox profile yet. Sign in once at xbox.com to create one, then try again.".into(),
        Some(2148916235) => "Xbox Live is not available in the country this account belongs to.".into(),
        Some(2148916236) | Some(2148916237) => "This account needs adult verification on the Xbox website before it can sign in.".into(),
        Some(2148916238) => "This is a child account. An adult must add it to a Microsoft family before it can sign in.".into(),
        Some(2148916227) => "This account has been banned from Xbox.".into(),
        Some(n) => format!("Xbox refused the sign-in (code {n})."),
        None => "Xbox refused the sign-in.".into(),
    }
}

async fn read_json<T: for<'de> Deserialize<'de>>(resp: Response) -> Result<T, Error> {
    let bytes = resp.bytes().await.map_err(http_err)?;
    serde_json::from_slice(&bytes).map_err(decode_err)
}

impl Auth {
    pub fn new(client_id: &str) -> Result<Auth, Error> {
        Auth::with(client_id, Endpoints::default(), Box::new(KeyringStore::new()))
    }

    pub fn with(client_id: &str, endpoints: Endpoints, store: Box<dyn TokenStore>) -> Result<Auth, Error> {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(http_err)?;
        Ok(Auth {
            client_id: client_id.to_string(),
            http,
            endpoints,
            store: Arc::from(store),
            poll_unit: Duration::from_secs(1),
        })
    }

    pub fn poll_unit(mut self, unit: Duration) -> Auth {
        self.poll_unit = unit;
        self
    }

    pub async fn begin(&self) -> Result<DeviceCode, Error> {
        let url = format!("{}/oauth2/v2.0/devicecode", self.endpoints.microsoft);
        let resp = self
            .http
            .post(url)
            .form(&[("client_id", self.client_id.as_str()), ("scope", SCOPE)])
            .send()
            .await
            .map_err(http_err)?;
        if !resp.status().is_success() {
            return Err(Error::Http(format!("Microsoft answered with status {}", resp.status().as_u16())));
        }
        let reply: DeviceCodeReply = read_json(resp).await?;
        Ok(DeviceCode {
            user_code: reply.user_code,
            verification_uri: reply.verification_uri,
            expires_in: reply.expires_in,
            interval: reply.interval.unwrap_or(5),
            device_code: reply.device_code,
        })
    }

    pub async fn finish(&self, code: &DeviceCode) -> Result<Signed, Error> {
        let unit = self.poll_unit;
        let deadline = tokio::time::Instant::now() + unit.saturating_mul(code.expires_in.min(u32::MAX as u64) as u32);
        let mut wait = unit.saturating_mul(code.interval.max(1) as u32);
        loop {
            tokio::time::sleep(wait).await;
            if tokio::time::Instant::now() >= deadline {
                return Err(Error::Expired);
            }
            match self.poll_once(code).await? {
                Polled::Pending => {}
                Polled::SlowDown => wait += unit.saturating_mul(5),
                Polled::Done(access, refresh) => {
                    let signed = self.chain(&access).await?;
                    if let Some(refresh) = refresh {
                        self.store.save(&refresh)?;
                    }
                    return Ok(signed);
                }
            }
        }
    }

    pub async fn restore(&self) -> Result<Option<Signed>, Error> {
        let Some(stored) = self.store.load()? else {
            return Ok(None);
        };
        let reply = self
            .token_request(&[
                ("grant_type", "refresh_token"),
                ("client_id", self.client_id.as_str()),
                ("refresh_token", stored.as_str()),
                ("scope", SCOPE),
            ])
            .await?;
        if let Some(err) = reply.error.as_deref() {
            if err == "invalid_grant" {
                self.store.clear()?;
                return Ok(None);
            }
            return Err(Error::Http(format!("Microsoft refused to renew the sign-in ({err})")));
        }
        let access = reply.access_token.ok_or_else(|| decode_err("missing access_token"))?;
        if let Some(rotated) = reply.refresh_token.as_deref() {
            self.store.save(rotated)?;
        }
        Ok(Some(self.chain(&access).await?))
    }

    pub fn sign_out(&self) -> Result<(), Error> {
        self.store.clear()
    }

    async fn token_request(&self, form: &[(&str, &str)]) -> Result<TokenReply, Error> {
        let url = format!("{}/oauth2/v2.0/token", self.endpoints.microsoft);
        let resp = self.http.post(url).form(form).send().await.map_err(http_err)?;
        read_json(resp).await
    }

    async fn poll_once(&self, code: &DeviceCode) -> Result<Polled, Error> {
        let reply = self
            .token_request(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("client_id", self.client_id.as_str()),
                ("device_code", code.device_code.as_str()),
            ])
            .await?;
        match reply.error.as_deref() {
            None => {
                let access = reply.access_token.ok_or_else(|| decode_err("missing access_token"))?;
                Ok(Polled::Done(access, reply.refresh_token))
            }
            Some("authorization_pending") => Ok(Polled::Pending),
            Some("slow_down") => Ok(Polled::SlowDown),
            Some("authorization_declined") => Err(Error::Denied),
            Some("expired_token") | Some("bad_verification_code") => Err(Error::Expired),
            Some(other) => Err(Error::Http(format!("Microsoft refused the sign-in ({other})"))),
        }
    }

    async fn chain(&self, ms_access: &str) -> Result<Signed, Error> {
        let xbl = self.xbox_user(ms_access).await?;
        let uhs = xbl
            .claims
            .and_then(|c| c.xui.into_iter().next())
            .map(|x| x.uhs)
            .ok_or_else(|| decode_err("missing user hash"))?;
        let xsts = self.xsts(&xbl.token).await?;
        let mc = self.minecraft_login(&uhs, &xsts).await?;
        let expires_at_ms = now_ms() + mc.expires_in.saturating_mul(1000) - SAFETY_MARGIN_MS;
        self.check_ownership(&mc.access_token).await?;
        let account = self.profile(&mc.access_token).await?;
        Ok(Signed { account, access_token: mc.access_token, expires_at_ms })
    }

    async fn xbox_user(&self, ms_access: &str) -> Result<XboxReply, Error> {
        let body = json!({
            "Properties": {
                "AuthMethod": "RPS",
                "SiteName": "user.auth.xboxlive.com",
                "RpsTicket": format!("d={ms_access}"),
            },
            "RelyingParty": "http://auth.xboxlive.com",
            "TokenType": "JWT",
        });
        let url = format!("{}/user/authenticate", self.endpoints.xbox_user);
        let resp = self.http.post(url).header("Accept", "application/json").json(&body).send().await.map_err(http_err)?;
        self.xbox_result(resp).await
    }

    async fn xsts(&self, xbl_token: &str) -> Result<String, Error> {
        let body = json!({
            "Properties": { "SandboxId": "RETAIL", "UserTokens": [xbl_token] },
            "RelyingParty": "rp://api.minecraftservices.com/",
            "TokenType": "JWT",
        });
        let url = format!("{}/xsts/authorize", self.endpoints.xsts);
        let resp = self.http.post(url).header("Accept", "application/json").json(&body).send().await.map_err(http_err)?;
        Ok(self.xbox_result(resp).await?.token)
    }

    async fn xbox_result(&self, resp: Response) -> Result<XboxReply, Error> {
        let status = resp.status();
        if status.is_success() {
            return read_json(resp).await;
        }
        if status == StatusCode::UNAUTHORIZED {
            let code = read_json::<XstsFailure>(resp).await.ok().and_then(|f| f.xerr);
            return Err(Error::Xbox(xbox_reason(code)));
        }
        Err(Error::Http(format!("Xbox answered with status {}", status.as_u16())))
    }

    async fn minecraft_login(&self, uhs: &str, xsts: &str) -> Result<McLogin, Error> {
        let body = json!({ "identityToken": format!("XBL3.0 x={uhs};{xsts}") });
        let url = format!("{}/authentication/login_with_xbox", self.endpoints.minecraft);
        let resp = self.http.post(url).header("Accept", "application/json").json(&body).send().await.map_err(http_err)?;
        let status = resp.status();
        if status == StatusCode::FORBIDDEN {
            return Err(Error::NotApproved);
        }
        if !status.is_success() {
            return Err(Error::Http(format!("Minecraft services answered with status {}", status.as_u16())));
        }
        read_json(resp).await
    }

    async fn check_ownership(&self, mc_token: &str) -> Result<(), Error> {
        let url = format!("{}/entitlements/mcstore", self.endpoints.minecraft);
        let resp = self.http.get(url).bearer_auth(mc_token).send().await.map_err(http_err)?;
        if !resp.status().is_success() {
            return Err(Error::Http(format!("Minecraft services answered with status {}", resp.status().as_u16())));
        }
        let ent: Entitlements = read_json(resp).await?;
        if ent.items.is_empty() { Err(Error::NoMinecraft) } else { Ok(()) }
    }

    async fn profile(&self, mc_token: &str) -> Result<Account, Error> {
        let url = format!("{}/minecraft/profile", self.endpoints.minecraft);
        let resp = self.http.get(url).bearer_auth(mc_token).send().await.map_err(http_err)?;
        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            return Err(Error::NoMinecraft);
        }
        if !status.is_success() {
            return Err(Error::Http(format!("Minecraft services answered with status {}", status.as_u16())));
        }
        let p: Profile = read_json(resp).await?;
        Ok(Account { name: p.name, uuid: p.id })
    }
}
