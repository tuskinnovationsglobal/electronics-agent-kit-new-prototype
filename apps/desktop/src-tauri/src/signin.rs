//! Sign in to a model provider in the browser, without pasting a key (ADR-0089).
//!
//! Only for a provider that documents this for third-party desktop apps. Today that is OpenRouter
//! (<https://openrouter.ai/docs/guides/overview/auth/oauth>): OAuth with PKCE, no client id and no
//! registration, a `http://localhost:<port>` callback, and an API key of the person's own account
//! as the result. EAK does not reuse another product's client id.
//!
//! The flow: [`SignInState::start`] listens on a random port of this computer only and builds the
//! address of the provider's page; [`SignInState::finish`] waits for the browser to come back,
//! checks the `state` value, exchanges the one-time code together with the PKCE verifier, and puts
//! the key into the same OS credential store as a pasted one. The key, the code and the verifier
//! are never logged, returned to the UI or written into an error message.
//!
//! [`open_page`] opens a web page in the system browser, only on hosts EAK itself names.

use crate::models::{ModelSettings, ProfileInput, ProviderView};
use eak_intelligence::message::CancelToken;
use eak_intelligence::provider::http::{default_transport, HttpRequest, HttpTransport};
use eak_intelligence::provider::ProviderError;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long the person has to finish in the browser.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(30);
/// A browser sends its short request at once; anything slower is dropped.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_REQUEST: usize = 8 * 1024;
const POLL: Duration = Duration::from_millis(50);
const CALLBACK_PATH: &str = "/callback";

/// A provider with a documented browser sign-in for third-party desktop apps.
#[derive(Debug, Clone)]
pub struct Provider {
    /// Catalog provider id.
    pub id: &'static str,
    pub label: &'static str,
    pub authorize_url: String,
    pub exchange_url: String,
}

/// The browser sign-ins EAK has; every other provider keeps the API key form.
pub fn provider(id: &str) -> Option<Provider> {
    (id == "openrouter").then(|| Provider {
        id: "openrouter",
        label: "OpenRouter",
        authorize_url: "https://openrouter.ai/auth".into(),
        exchange_url: "https://openrouter.ai/api/v1/auth/keys".into(),
    })
}

/// URL-safe base64 without padding (RFC 4648 §5), as PKCE wants it.
fn base64url(bytes: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| (n << 8) | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..=chunk.len() {
            out.push(char::from(SET[(n >> (18 - 6 * i)) as usize & 63]));
        }
    }
    out
}

/// 256 random bits from the operating system.
fn random_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("no random numbers from the system: {e}"))?;
    Ok(base64url(&bytes))
}

/// The PKCE S256 challenge of a verifier (RFC 7636 §4.2).
fn challenge(verifier: &str) -> String {
    base64url(&Sha256::digest(verifier.as_bytes()))
}

fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn percent_decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'+' => b' ',
            b'%' => {
                let hi = char::from(bytes.next()?).to_digit(16)?;
                let lo = char::from(bytes.next()?).to_digit(16)?;
                u8::try_from(hi * 16 + lo).ok()?
            }
            b => b,
        });
    }
    String::from_utf8(out).ok()
}

/// Compare without stopping at the first difference.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// What one request to the callback address means.
#[derive(Debug, PartialEq, Eq)]
enum Callback {
    Code(String),
    /// The person said no on the provider's page.
    Denied,
    /// Not ours (a favicon, another page, a wrong `state`): keep waiting.
    Ignore(u16),
}

/// Judge a request head: a GET of the callback path, addressed to this computer, with our `state`.
fn read_callback(head: &str, port: u16, state: &str) -> Callback {
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (Some("GET"), Some(target)) = (first.next(), first.next()) else {
        return Callback::Ignore(405);
    };
    // A page on another site that points its own name at this computer is not the provider.
    let host = lines
        .take_while(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("host"))
        .map(|(_, v)| v.trim());
    let ours = ["localhost", "127.0.0.1", "[::1]"].map(|h| format!("{h}:{port}"));
    if !host.is_some_and(|h| ours.iter().any(|o| o == h)) {
        return Callback::Ignore(400);
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != CALLBACK_PATH {
        return Callback::Ignore(404);
    }
    let value = |name: &str| {
        query
            .split('&')
            .filter_map(|p| p.split_once('='))
            .find(|(k, _)| *k == name)
            .and_then(|(_, v)| percent_decode(v))
            .filter(|v| !v.is_empty())
    };
    let returned = value("state");
    if returned.as_deref().is_some_and(|s| !same(s, state)) {
        return Callback::Ignore(400);
    }
    // OpenRouter sends no `state` back when the person declines. A forged refusal can only end
    // the wait, never sign anybody in.
    if value("error").is_some() {
        return Callback::Denied;
    }
    match (returned, value("code")) {
        (Some(_), Some(code)) => Callback::Code(code),
        _ => Callback::Ignore(400),
    }
}

fn answer(mut to: &TcpStream, status: u16, title: &str, text: &str) {
    let body = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>{title}</title><body style=\"font:16px system-ui,sans-serif;margin:15vh auto;max-width:28em;text-align:center\"><h1 style=\"font-size:22px\">{title}</h1><p>{text}</p></body></html>"
    );
    let reason = if status == 200 { "OK" } else { "Not accepted" };
    // The browser may be gone already; the sign-in does not depend on this page.
    let _ = write!(
        to,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = to.flush();
}

/// The head of one request, or `None` when it is too slow or too long.
fn read_head(mut from: &TcpStream) -> Option<String> {
    from.set_nonblocking(false).ok()?;
    from.set_write_timeout(Some(REQUEST_TIMEOUT)).ok()?;
    let end = Instant::now() + REQUEST_TIMEOUT;
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let left = end.checked_duration_since(Instant::now())?;
        from.set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .ok()?;
        let n = from.read(&mut buf).ok().filter(|n| *n > 0)?;
        head.extend_from_slice(&buf[..n]);
        if head.len() > MAX_REQUEST {
            return None;
        }
    }
    String::from_utf8(head).ok()
}

/// Listen on one random port of this computer. `localhost` can mean either loopback address, so
/// both are taken; a computer without IPv6 uses the first alone.
fn listen() -> Result<(Vec<TcpListener>, u16), String> {
    let failed = |e: std::io::Error| format!("EAK could not wait for the browser: {e}");
    for _ in 0..10 {
        let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(failed)?;
        let port = v4.local_addr().map_err(failed)?.port();
        let mut all = vec![v4];
        match TcpListener::bind((Ipv6Addr::LOCALHOST, port)) {
            Ok(v6) => all.push(v6),
            // Another program has this port there and could receive our callback: try another one.
            Err(e) if e.kind() == ErrorKind::AddrInUse => continue,
            Err(_) => {}
        }
        for l in &all {
            l.set_nonblocking(true).map_err(failed)?;
        }
        return Ok((all, port));
    }
    Err("EAK could not wait for the browser: no free port".into())
}

/// One sign-in in progress. Used once.
struct Flow {
    provider: Provider,
    listeners: Vec<TcpListener>,
    port: u16,
    state: String,
    verifier: String,
    ends: Instant,
    cancel: CancelToken,
}

impl Flow {
    fn new(provider: Provider, timeout: Duration) -> Result<Flow, String> {
        let (listeners, port) = listen()?;
        Ok(Flow {
            provider,
            listeners,
            port,
            state: random_token()?,
            verifier: random_token()?,
            ends: Instant::now() + timeout,
            cancel: CancelToken::new(),
        })
    }

    fn url(&self) -> String {
        let callback = format!("http://localhost:{}{CALLBACK_PATH}", self.port);
        format!(
            "{}?callback_url={}&code_challenge={}&code_challenge_method=S256&state={}&key_label=EAK",
            self.provider.authorize_url,
            percent_encode(&callback),
            challenge(&self.verifier),
            self.state
        )
    }

    fn wait_for_code(&self) -> Result<String, String> {
        let name = self.provider.label;
        loop {
            if self.cancel.is_cancelled() {
                return Err("The sign-in was cancelled.".into());
            }
            if Instant::now() >= self.ends {
                return Err(format!(
                    "{name} did not answer in time. Press Sign in to try again."
                ));
            }
            let Some(browser) = self.listeners.iter().find_map(|l| l.accept().ok()) else {
                std::thread::sleep(POLL);
                continue;
            };
            let browser = browser.0;
            let Some(head) = read_head(&browser) else {
                continue;
            };
            match read_callback(&head, self.port, &self.state) {
                Callback::Code(code) => {
                    let text = "You can close this page. EAK finishes the sign-in now.";
                    answer(&browser, 200, "Return to EAK", text);
                    return Ok(code);
                }
                Callback::Denied => {
                    let text = "Nothing was connected. You can close this page.";
                    answer(&browser, 200, "Sign-in declined", text);
                    return Err(format!("The sign-in was declined on the {name} page."));
                }
                Callback::Ignore(status) => {
                    let text = "This address belongs to a sign-in that EAK did not start.";
                    answer(&browser, status, "Not accepted", text);
                }
            }
        }
    }

    /// Trade the one-time code for the key. Neither is ever part of an error.
    fn exchange(&self, code: &str, http: &dyn HttpTransport) -> Result<String, String> {
        let name = self.provider.label;
        let body = serde_json::json!({
            "code": code,
            "code_verifier": self.verifier,
            "code_challenge_method": "S256",
        });
        let request = HttpRequest {
            url: self.provider.exchange_url.clone(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: body.to_string(),
            timeout: EXCHANGE_TIMEOUT,
        };
        let response = http.post(request, &self.cancel).map_err(|e| match e {
            ProviderError::Cancelled => "The sign-in was cancelled.".to_string(),
            ProviderError::Timeout => {
                format!("{name} did not answer in time. Press Sign in to try again.")
            }
            _ => {
                format!("EAK could not reach {name}. Check your internet connection and try again.")
            }
        })?;
        if response.status != 200 {
            return Err(format!(
                "{name} did not accept the sign-in (HTTP {}). Press Sign in to try again.",
                response.status
            ));
        }
        serde_json::from_str::<serde_json::Value>(&response.body)
            .ok()
            .and_then(|v| v.get("key")?.as_str().map(|k| k.trim().to_string()))
            .filter(|k| !k.is_empty())
            .ok_or_else(|| format!("{name} answered without a key. Press Sign in to try again."))
    }
}

/// Keep the key where a pasted one goes: on the provider's saved entry, or a new one.
fn store(models: &ModelSettings, provider: &Provider, key: &str) -> Result<ProviderView, String> {
    let saved = models.list()?;
    match saved.iter().find(|p| p.profile.provider == provider.id) {
        Some(p) => models.set_key(&p.profile.id, key),
        None => models.save(
            ProfileInput::new(provider.label, provider.id),
            Some(key.to_string()),
        ),
    }
}

/// The address of the provider's sign-in page, for the browser and as text to copy.
#[derive(Debug, Clone, Serialize)]
pub struct Started {
    pub url: String,
    /// False when EAK could not start the browser: the person opens the address.
    pub opened: bool,
}

pub struct SignInState {
    waiting: Mutex<Option<Flow>>,
    /// Stops the current sign-in, also after `finish` took it.
    cancel: Mutex<CancelToken>,
    http: Arc<dyn HttpTransport>,
    timeout: Duration,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // The data is replaced whole, so a panicked holder leaves it usable.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl SignInState {
    pub fn system() -> SignInState {
        SignInState::new(default_transport(), SIGN_IN_TIMEOUT)
    }

    pub fn new(http: Arc<dyn HttpTransport>, timeout: Duration) -> SignInState {
        SignInState {
            waiting: Mutex::new(None),
            cancel: Mutex::new(CancelToken::new()),
            http,
            timeout,
        }
    }

    /// Start a sign-in and return the page to open. An earlier one that is still open ends.
    pub fn start(&self, id: &str) -> Result<String, String> {
        let provider = provider(id).ok_or_else(|| {
            format!("{id} has no browser sign-in for apps like EAK: use an API key")
        })?;
        self.cancel();
        let flow = Flow::new(provider, self.timeout)?;
        let url = flow.url();
        *lock(&self.cancel) = flow.cancel.clone();
        *lock(&self.waiting) = Some(flow);
        Ok(url)
    }

    /// Wait for the browser, then store the key. Returns the provider, never the key.
    pub fn finish(&self, id: &str, models: &ModelSettings) -> Result<ProviderView, String> {
        let flow = lock(&self.waiting)
            .take()
            .filter(|f| f.provider.id == id)
            .ok_or("No sign-in is open. Press Sign in again.")?;
        let code = flow.wait_for_code()?;
        let key = flow.exchange(&code, self.http.as_ref())?;
        if flow.cancel.is_cancelled() {
            return Err("The sign-in was cancelled.".into());
        }
        store(models, &flow.provider, &key)
    }

    pub fn cancel(&self) {
        lock(&self.cancel).cancel();
        *lock(&self.waiting) = None;
    }
}

/// Sites EAK links to: vendors' install pages, sign-in pages and pages to create a key.
const SITES: [&str; 19] = [
    "aistudio.google.com",
    "api.together.ai",
    "app.fireworks.ai",
    "build.nvidia.com",
    "cloud.cerebras.ai",
    "code.claude.com",
    "console.anthropic.com",
    "console.groq.com",
    "console.mistral.ai",
    "console.x.ai",
    "geminicli.com",
    "learn.chatgpt.com",
    "lmstudio.ai",
    "moonshotai.github.io",
    "ollama.com",
    "opencode.ai",
    "openrouter.ai",
    "platform.deepseek.com",
    "platform.openai.com",
];

/// `url` when it is an `https` page on one of [`SITES`], made of plain URL characters only.
fn known_page(url: &str) -> Result<&str, String> {
    let plain = url
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-._~:/?#&=%+".contains(&b));
    let host = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?', '#']).next());
    match host {
        Some(h) if plain && SITES.contains(&h) => Ok(url),
        _ => Err("EAK does not open this address".into()),
    }
}

/// Open a known page in the person's own browser. No shell is involved.
pub fn open_page(url: &str) -> Result<(), String> {
    let url = known_page(url)?;
    let (program, args): (&str, &[&str]) = if cfg!(windows) {
        ("rundll32.exe", &["url.dll,FileProtocolHandler"])
    } else if cfg!(target_os = "macos") {
        ("open", &[])
    } else {
        ("xdg-open", &[])
    };
    let mut child = Command::new(program)
        .args(args)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("EAK could not open the browser ({e}). Copy the address instead."))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub mod cmd {
    use super::*;
    use tauri::State;

    #[tauri::command(async)]
    pub fn provider_sign_in_start(
        state: State<'_, SignInState>,
        provider: String,
    ) -> Result<Started, String> {
        let url = state.start(&provider)?;
        let opened = open_page(&url).is_ok();
        Ok(Started { url, opened })
    }

    /// Answers when the person is done in the browser, or after five minutes.
    #[tauri::command(async)]
    pub fn provider_sign_in_finish(
        state: State<'_, SignInState>,
        models: State<'_, ModelSettings>,
        provider: String,
    ) -> Result<ProviderView, String> {
        state.finish(&provider, &models)
    }

    #[tauri::command]
    pub fn provider_sign_in_cancel(state: State<'_, SignInState>) {
        state.cancel();
    }

    #[tauri::command(async)]
    pub fn open_web_page(url: String) -> Result<(), String> {
        open_page(&url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::MemoryKeyStore;
    use eak_intelligence::provider::http::HttpResponse;

    /// The provider's exchange endpoint: keeps the request and gives a fixed answer.
    struct Exchange {
        status: u16,
        body: &'static str,
        seen: Mutex<Vec<String>>,
    }

    impl HttpTransport for Exchange {
        fn post(&self, r: HttpRequest, _: &CancelToken) -> Result<HttpResponse, ProviderError> {
            assert_eq!(r.url, "https://openrouter.ai/api/v1/auth/keys");
            lock(&self.seen).push(r.body);
            Ok(HttpResponse {
                status: self.status,
                body: self.body.into(),
                retry_after: None,
            })
        }
        fn get(&self, _: HttpRequest, _: &CancelToken) -> Result<HttpResponse, ProviderError> {
            Err(ProviderError::Cancelled)
        }
    }

    fn exchange(status: u16, body: &'static str) -> Arc<Exchange> {
        Arc::new(Exchange {
            status,
            body,
            seen: Mutex::new(vec![]),
        })
    }

    fn models() -> ModelSettings {
        ModelSettings::new(
            None,
            Arc::new(MemoryKeyStore::default()),
            default_transport(),
        )
        .unwrap()
    }

    fn param(url: &str, name: &str) -> String {
        let query = url.split_once('?').unwrap().1;
        let value = query
            .split('&')
            .find_map(|p| p.strip_prefix(&format!("{name}=")));
        percent_decode(value.unwrap()).unwrap()
    }

    fn port(url: &str) -> u16 {
        let callback = param(url, "callback_url");
        let rest = callback.strip_prefix("http://localhost:").unwrap();
        rest.strip_suffix("/callback").unwrap().parse().unwrap()
    }

    /// What the browser gets for `target`.
    fn browse(port: u16, target: &str) -> String {
        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        write!(s, "GET {target} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn the_challenge_is_the_one_in_rfc_7636() {
        // RFC 7636 appendix B.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        // RFC 4648 §10, without padding.
        let coded = ["", "f", "fo", "foo", "foob"].map(|s| base64url(s.as_bytes()));
        assert_eq!(coded, ["", "Zg", "Zm8", "Zm9v", "Zm9vYg"]);
        let (a, b) = (random_token().unwrap(), random_token().unwrap());
        assert_eq!(a.len(), 43, "the shortest verifier RFC 7636 allows");
        assert_ne!(a, b);
    }

    #[test]
    fn the_page_address_carries_the_challenge_and_never_the_verifier() {
        let flow = Flow::new(provider("openrouter").unwrap(), SIGN_IN_TIMEOUT).unwrap();
        let url = flow.url();
        assert!(
            url.starts_with("https://openrouter.ai/auth?callback_url=http%3A%2F%2Flocalhost%3A")
        );
        assert_eq!(param(&url, "code_challenge"), challenge(&flow.verifier));
        assert_eq!(param(&url, "code_challenge_method"), "S256");
        assert_eq!(param(&url, "state"), flow.state);
        assert!(!url.contains(&flow.verifier));
        assert!(known_page(&url).is_ok(), "EAK can open it");
        for l in &flow.listeners {
            assert!(l.local_addr().unwrap().ip().is_loopback());
        }
    }

    #[test]
    fn only_our_own_callback_counts() {
        let ask = |line: &str, host: &str| {
            read_callback(
                &format!("{line} HTTP/1.1\r\nHost: {host}\r\n\r\n"),
                5000,
                "st",
            )
        };
        let ok = "GET /callback?code=a%2Fb&state=st";
        assert_eq!(ask(ok, "localhost:5000"), Callback::Code("a/b".into()));
        assert_eq!(ask(ok, "127.0.0.1:5000"), Callback::Code("a/b".into()));
        // Another site's name, or another port.
        assert_eq!(ask(ok, "evil.example:5000"), Callback::Ignore(400));
        assert_eq!(ask(ok, "localhost:5001"), Callback::Ignore(400));
        for bad in [
            "GET /callback?code=x&state=other",
            "GET /callback?code=x",
            "GET /callback?state=st",
            "GET /callback?code=%zz&state=st",
            "GET /callback?error=access_denied&state=other",
        ] {
            assert_eq!(ask(bad, "localhost:5000"), Callback::Ignore(400), "{bad}");
        }
        assert_eq!(
            ask("GET /favicon.ico", "localhost:5000"),
            Callback::Ignore(404)
        );
        assert_eq!(
            ask("POST /callback?code=x&state=st", "localhost:5000"),
            Callback::Ignore(405)
        );
        // The provider sends no state back when the person declines.
        let denied = ask("GET /callback?error=access_denied", "localhost:5000");
        assert_eq!(denied, Callback::Denied);
        assert_eq!(read_callback("", 5000, "st"), Callback::Ignore(405));
    }

    #[test]
    fn a_sign_in_stores_the_key_and_works_once() {
        let http = exchange(200, r#"{"key":"sk-or-test"}"#);
        let state = SignInState::new(http.clone(), Duration::from_secs(20));
        let models = models();
        let url = state.start("openrouter").unwrap();
        let p = port(&url);
        let target = format!("/callback?code=one-time&state={}", param(&url, "state"));
        let view = std::thread::scope(|s| {
            let done = s.spawn(|| state.finish("openrouter", &models));
            // A forged answer does not end the wait.
            assert!(browse(p, "/callback?code=evil&state=guess").starts_with("HTTP/1.1 400"));
            assert!(browse(p, &target).contains("Return to EAK"));
            done.join().unwrap().unwrap()
        });
        assert!(view.has_key);
        assert_eq!(view.profile.provider, "openrouter");
        // Signed in is not yet connected: only a connection test says that.
        assert_eq!(
            view.profile.status.state,
            crate::models::StatusState::Untested
        );
        assert!(!serde_json::to_string(&view).unwrap().contains("sk-or-test"));
        let seen = lock(&http.seen).clone();
        assert_eq!(seen.len(), 1, "the forged code was never sent");
        let sent: serde_json::Value = serde_json::from_str(&seen[0]).unwrap();
        assert_eq!(sent["code"], "one-time");
        assert_eq!(sent["code_challenge_method"], "S256");
        assert_eq!(
            challenge(sent["code_verifier"].as_str().unwrap()),
            param(&url, "code_challenge")
        );
        // Single use: nobody listens any more, and there is nothing left to finish.
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, p)).is_err());
        assert!(state.finish("openrouter", &models).is_err());

        // Signing in again renews the key of the same entry.
        let again = store(&models, &provider("openrouter").unwrap(), "sk-or-new").unwrap();
        assert_eq!(again.profile.id, view.profile.id);
        assert_eq!(models.list().unwrap().len(), 1);
    }

    #[test]
    fn a_refused_exchange_says_so_without_the_code_or_the_answer() {
        for (status, body) in [(403, "secret-body"), (200, "secret-body"), (200, "{}")] {
            let flow = Flow::new(provider("openrouter").unwrap(), SIGN_IN_TIMEOUT).unwrap();
            let e = flow
                .exchange("one-time", exchange(status, body).as_ref())
                .unwrap_err();
            assert!(e.contains("OpenRouter"), "{e}");
            for secret in ["one-time", "secret-body", flow.verifier.as_str()] {
                assert!(!e.contains(secret), "{e}");
            }
        }
    }

    #[test]
    fn declining_waiting_too_long_and_cancelling_end_the_sign_in() {
        let models = models();
        let http = exchange(200, "{}");
        let state = SignInState::new(http.clone(), Duration::from_secs(20));
        let url = state.start("openrouter").unwrap();
        let e = std::thread::scope(|s| {
            let done = s.spawn(|| state.finish("openrouter", &models));
            browse(port(&url), "/callback?error=access_denied");
            done.join().unwrap().unwrap_err()
        });
        assert!(e.contains("declined"), "{e}");

        state.start("openrouter").unwrap();
        let e = std::thread::scope(|s| {
            let done = s.spawn(|| state.finish("openrouter", &models));
            std::thread::sleep(Duration::from_millis(200));
            state.cancel();
            done.join().unwrap().unwrap_err()
        });
        assert!(e.contains("cancelled") || e.contains("No sign-in"), "{e}");

        let short = SignInState::new(http.clone(), Duration::from_millis(100));
        short.start("openrouter").unwrap();
        let e = short.finish("openrouter", &models).unwrap_err();
        assert!(e.contains("in time"), "{e}");
        assert!(lock(&http.seen).is_empty() && models.list().unwrap().is_empty());
    }

    #[test]
    fn providers_without_a_documented_flow_keep_the_key_form() {
        let state = SignInState::new(exchange(200, "{}"), SIGN_IN_TIMEOUT);
        for id in ["anthropic", "openai", "google", "mistral", ""] {
            assert!(state.start(id).unwrap_err().contains("API key"), "{id}");
        }
    }

    #[test]
    fn only_pages_eak_names_are_opened() {
        for bad in [
            "http://openrouter.ai/keys",
            "https://openrouter.ai.evil.example/",
            "https://openrouter.ai@evil.example/",
            "https://openrouter.ai:8443/",
            "file:///etc/passwd",
            "https://openrouter.ai/\" & calc",
            "https://openrouter.ai/$(id)",
            "",
        ] {
            assert!(known_page(bad).is_err(), "{bad}");
        }
        // Every page the UI and the agents link to can be opened.
        let links = include_str!("../../src/links.ts");
        let pages: Vec<&str> = links
            .split('"')
            .filter(|s| s.starts_with("https://"))
            .collect();
        assert!(pages.len() >= 10, "{pages:?}");
        for page in pages {
            assert!(known_page(page).is_ok(), "{page}");
        }
        for tool in eak_agents::builtin_tools() {
            assert!(known_page(tool.install_url()).is_ok(), "{}", tool.id());
        }
    }
}
