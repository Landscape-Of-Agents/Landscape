// The GitHub REST transport. The publisher and the worker talk to GitHub only through the Transport
// trait, so the same code runs against the live API (Live, over ureq with rustls) and against the
// recording fakes in the tests (which stay in the tests). Authentication is the GitHub App's: a
// short JWT signed with the App's RSA key (RS256 through ring) buys an installation token, cached
// until shortly before it expires. Rate-limit headers are surfaced to the caller, which defers the
// work instead of retrying in a loop.

use std::collections::BTreeMap;
use std::sync::Mutex;

use base64::Engine;
use serde_json::{json, Value};

/** A response, with what rate limiting and pagination need
 * Fields
    - status: u16 - HTTP status
    - body: Value - parsed JSON (Null when empty or not JSON)
    - retry_after: Option<u64> - seconds to wait (Retry-After)
    - remaining: Option<u64> - X-RateLimit-Remaining
    - reset: Option<u64> - X-RateLimit-Reset (Unix seconds)
    - next: Option<String> - the rel="next" link's path, when paginated
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct Response {
    pub(crate) status: u16,
    pub(crate) body: Value,
    pub(crate) retry_after: Option<u64>,
    pub(crate) remaining: Option<u64>,
    pub(crate) reset: Option<u64>,
    pub(crate) next: Option<String>,
}

/** How requests reach GitHub */
pub(crate) trait Transport {
    /** Send one request
     * Input
        - method: &str - GET, POST, PATCH
        - path: &str - path below the API root ("/repos/o/r/check-runs")
        - authorization: &str - the Authorization header value
        - body: Option<&Value> - JSON body
     * Output
        - Result<Response, String> - Error only when nothing came back (network, TLS)
    */
    fn send(
        &self,
        method: &str,
        path: &str,
        authorization: &str,
        body: Option<&Value>,
    ) -> Result<Response, String>;
}

/** The live API
 * Fields
    - api: String - API root
    - agent: ureq::Agent - HTTP agent
*/
pub(crate) struct Live {
    api: String,
    agent: ureq::Agent,
}

impl Live {
    /** A client for an API root
     * Input
        - api: &str - "https://api.github.com" or a GitHub Enterprise Server API root
     * Output
        - Live
    */
    pub(crate) fn new(api: &str) -> Self {
        Self {
            api: api.trim_end_matches('/').to_string(),
            agent: ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(30))
                .build(),
        }
    }
}

/** Read the rate-limit and pagination headers of a ureq response
 * Input
    - response: &ureq::Response - response
    - api: &str - API root (stripped from links)
 * Output
    - (Option<u64>, Option<u64>, Option<u64>, Option<String>) - retry-after, remaining, reset, next
*/
fn headers(
    response: &ureq::Response,
    api: &str,
) -> (Option<u64>, Option<u64>, Option<u64>, Option<String>) {
    let number = |name: &str| {
        response
            .header(name)
            .and_then(|value| value.trim().parse::<u64>().ok())
    };
    let next = response.header("link").and_then(|link| {
        link.split(',')
            .find(|part| part.contains("rel=\"next\""))
            .and_then(|part| part.split(';').next())
            .map(|url| {
                url.trim()
                    .trim_start_matches('<')
                    .trim_end_matches('>')
                    .trim_start_matches(api)
                    .to_string()
            })
    });
    (
        number("retry-after"),
        number("x-ratelimit-remaining"),
        number("x-ratelimit-reset"),
        next,
    )
}

impl Transport for Live {
    /** See the trait
     * Input
        - method, path, authorization, body - the request
     * Output
        - Result<Response, String>
    */
    fn send(
        &self,
        method: &str,
        path: &str,
        authorization: &str,
        body: Option<&Value>,
    ) -> Result<Response, String> {
        let request = self
            .agent
            .request(method, &format!("{}{path}", self.api))
            .set("Accept", "application/vnd.github+json")
            .set("X-GitHub-Api-Version", "2022-11-28")
            .set("User-Agent", "crane-pr-verifier")
            .set("Authorization", authorization);
        let result = match body {
            Some(body) => request.send_json(body.clone()),
            None => request.call(),
        };
        let response = match result {
            Ok(response) => response,
            Err(ureq::Error::Status(_, response)) => response,
            Err(error) => {
                return Err(format!(
                    "TRANSIENT: {}",
                    crate::telemetry::redact::strip_url_credentials(&error.to_string())
                ))
            }
        };
        let status = response.status();
        let (retry_after, remaining, reset, next) = headers(&response, &self.api);
        let text = response.into_string().unwrap_or_default();
        Ok(Response {
            status,
            body: serde_json::from_str(&text).unwrap_or(Value::Null),
            retry_after,
            remaining,
            reset,
            next,
        })
    }
}

/** Classify a response that did not succeed into the error the worker acts on
 * Input
    - response: &Response - response
    - what: &str - what was attempted
 * Output
    - String - "RATE_LIMITED:<unix seconds to retry>", "PERMISSION_LOST: ...", "TRANSIENT: ...",
      or "REJECTED: ..."
*/
pub(crate) fn failure(response: &Response, what: &str) -> String {
    let now = crate::platform::now_unix();
    let limited = response.status == 429
        || (response.status == 403
            && (response.remaining == Some(0) || response.retry_after.is_some()));
    if limited {
        let at = response
            .retry_after
            .map(|seconds| now + seconds)
            .or(response.reset)
            .unwrap_or(now + 60);
        return format!("RATE_LIMITED:{at}");
    }
    let message = response.body["message"]
        .as_str()
        .unwrap_or("")
        .chars()
        .take(200)
        .collect::<String>();
    match response.status {
        401 | 403 | 404 => format!(
            "PERMISSION_LOST: {what} returned {} ({message}); check the installation's access",
            response.status
        ),
        500..=599 => format!("TRANSIENT: {what} returned {}", response.status),
        status => format!("REJECTED: {what} returned {status} ({message})"),
    }
}

/** Base64url without padding
 * Input
    - bytes: &[u8] - data
 * Output
    - String
*/
fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/** A GitHub App JWT (RS256), valid for nine minutes
 * Input
    - app_id: u64 - App ID
    - pem: &str - the App's private key (PKCS#1 "RSA PRIVATE KEY" or PKCS#8 "PRIVATE KEY")
 * Output
    - Result<String, String>
*/
pub(crate) fn app_jwt(app_id: u64, pem: &str) -> Result<String, String> {
    let body = pem
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect::<String>();
    let der = base64::engine::general_purpose::STANDARD
        .decode(body.trim())
        .map_err(|_| "APP_KEY_INVALID: the private key is not PEM".to_string())?;
    let pair = if pem.contains("BEGIN RSA PRIVATE KEY") {
        ring::signature::RsaKeyPair::from_der(&der)
    } else {
        ring::signature::RsaKeyPair::from_pkcs8(&der)
    }
    .map_err(|_| "APP_KEY_INVALID: the private key is not an RSA key ring accepts".to_string())?;
    let now = crate::platform::now_unix();
    let header = b64url(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = b64url(
        json!({"iat": now.saturating_sub(60), "exp": now + 540, "iss": app_id.to_string()})
            .to_string()
            .as_bytes(),
    );
    let message = format!("{header}.{claims}");
    let mut signature = vec![0; pair.public().modulus_len()];
    pair.sign(
        &ring::signature::RSA_PKCS1_SHA256,
        &ring::rand::SystemRandom::new(),
        message.as_bytes(),
        &mut signature,
    )
    .map_err(|_| "APP_KEY_INVALID: signing failed".to_string())?;
    Ok(format!("{message}.{}", b64url(&signature)))
}

/** Installation tokens, cached per installation
 * Fields
    - app_id: u64 - App ID
    - pem: String - the App's private key
    - cache: Mutex<BTreeMap<u64, (String, u64)>> - token and Unix expiry per installation
*/
pub(crate) struct Tokens {
    app_id: u64,
    pem: String,
    cache: Mutex<BTreeMap<u64, (String, u64)>>,
}

impl Tokens {
    /** Tokens from the App's key file (CRANE_GITHUB_APP_PRIVATE_KEY_FILE)
     * Input
        - app_id: u64 - App ID
     * Output
        - Result<Tokens, String> - Error APP_KEY_MISSING
    */
    pub(crate) fn from_environment(app_id: u64) -> Result<Self, String> {
        let path = std::env::var("CRANE_GITHUB_APP_PRIVATE_KEY_FILE").map_err(|_| {
            "APP_KEY_MISSING: set CRANE_GITHUB_APP_PRIVATE_KEY_FILE to the App's private key"
                .to_string()
        })?;
        let pem = std::fs::read_to_string(&path)
            .map_err(|error| format!("APP_KEY_MISSING: {path}: {error}"))?;
        Ok(Self {
            app_id,
            pem,
            cache: Mutex::new(BTreeMap::new()),
        })
    }

    /** The Authorization header for an installation
     * Input
        - transport: &dyn Transport - API
        - installation: u64 - installation ID
     * Output
        - Result<String, String> - "token ..."; Error as classified by failure()
    */
    pub(crate) fn authorization(
        &self,
        transport: &dyn Transport,
        installation: u64,
    ) -> Result<String, String> {
        let now = crate::platform::now_unix();
        if let Some((token, expires)) = self
            .cache
            .lock()
            .map_err(|_| "token cache poisoned".to_string())?
            .get(&installation)
        {
            if *expires > now + 120 {
                return Ok(format!("token {token}"));
            }
        }
        let jwt = app_jwt(self.app_id, &self.pem)?;
        let response = transport.send(
            "POST",
            &format!("/app/installations/{installation}/access_tokens"),
            &format!("Bearer {jwt}"),
            None,
        )?;
        if response.status != 201 {
            return Err(failure(&response, "creating an installation token"));
        }
        let token = response.body["token"]
            .as_str()
            .ok_or("REJECTED: no token in the response")?
            .to_string();
        self.cache
            .lock()
            .map_err(|_| "token cache poisoned".to_string())?
            .insert(installation, (token.clone(), now + 3000));
        Ok(format!("token {token}"))
    }
}
