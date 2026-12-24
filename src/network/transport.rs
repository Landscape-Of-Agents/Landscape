// One versioned transport (crane-network-transport/v1) between workers and the broker. Both
// implementations end in the same Broker::handle, so local wrappers and remote workers get the same
// decisions:
//   Local - the calling process opens the durable store directly (same machine, same CRANE_HOME)
//   Http  - POST /v1/network/OP to a broker started with 'crane network broker'; the sender is
//           identified by its bearer credential, administrative calls by a signed admin proof;
//           a person's local operator view is never accepted over the network
// The broker server is HTTP/1.1 on std sockets (one thread per connection, bounded request size,
// long polling for inboxes). On loopback it may run without TLS; any other address needs a
// certificate (--tls-cert, --tls-key), so credentials never cross a network in the clear. Workers
// on other machines trust a private CA with CRANE_NETWORK_CA (a PEM file).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::broker::{admin_message, Auth, Broker, Outcome, Refusal, ADMIN_DOMAIN};
use crate::governance::workspace::Workspace;
use crate::platform::now_millis;

/** Name and version of the transport */
pub(crate) const TRANSPORT_VERSION: &str = "crane-network-transport/v1";

/** Largest request body the broker reads */
const MAX_BODY: usize = 2 * 1024 * 1024;

/** Longest a long-polling inbox call waits */
const MAX_WAIT_MS: u64 = 25_000;

/** A way to reach the broker */
pub(crate) trait Transport {
    /** Call one broker operation
     * Input
        - op: &str - operation
        - auth: &Auth - credentials
        - body: &Value - request body
     * Output
        - Result<Outcome, String> the broker's answer, or why it could not be reached
    */
    fn call(&self, op: &str, auth: &Auth, body: &Value) -> Result<Outcome, String>;

    /** Describe the transport for people
     * Input
        - None (uses self)
     * Output
        - String
    */
    fn describe(&self) -> String;
}

/** The local transport: the durable store on this machine
 * Fields
    - workspace: Workspace - repository
*/
pub(crate) struct Local {
    pub(crate) workspace: Workspace,
}

impl Transport for Local {
    /** Call the broker in this process
     * Input
        - op: &str - operation
        - auth: &Auth - credentials
        - body: &Value - request body
     * Output
        - Result<Outcome, String>
    */
    fn call(&self, op: &str, auth: &Auth, body: &Value) -> Result<Outcome, String> {
        match Broker::open(&self.workspace) {
            Ok(broker) => broker.handle(op, auth, body, now_millis()),
            Err(error) => Ok(Err(closed(error))),
        }
    }

    /** Describe the transport
     * Input
        - None (uses self)
     * Output
        - String
    */
    fn describe(&self) -> String {
        "local store".into()
    }
}

/** The HTTP transport to a running broker
 * Fields
    - base: String - broker URL, such as http://127.0.0.1:7461
*/
pub(crate) struct Http {
    pub(crate) base: String,
}

impl Transport for Http {
    /** Call the broker over HTTP
     * Input
        - op: &str - operation
        - auth: &Auth - credentials (Local is refused: operator views over the network need a proof)
        - body: &Value - request body
     * Output
        - Result<Outcome, String>
    */
    fn call(&self, op: &str, auth: &Auth, body: &Value) -> Result<Outcome, String> {
        let url = format!("{}/v1/network/{op}", self.base.trim_end_matches('/'));
        let request = agent()?
            .post(&url)
            .timeout(Duration::from_millis(MAX_WAIT_MS + 10_000))
            .set("X-Crane-Contract", TRANSPORT_VERSION);
        let request = match auth {
            Auth::Token(token) => request.set("Authorization", &format!("Bearer {token}")),
            Auth::Admin {
                public_key,
                signed_at,
                signature,
            } => request.set(
                "X-Crane-Admin",
                &json!({"public_key": public_key, "signed_at": signed_at, "signature": signature}).to_string(),
            ),
            Auth::Local => {
                return Err("operator views over the network need an admin proof; run the command as a person with an admin key, or without --broker on the broker's machine".into())
            }
        };
        let response = match request.send_json(body.clone()) {
            Ok(response) => response,
            Err(ureq::Error::Status(_, response)) => response,
            Err(error) => {
                return Err(format!(
                    "the broker at {} cannot be reached: {error}",
                    self.base
                ))
            }
        };
        let answer: Value = response
            .into_json()
            .map_err(|error| format!("the broker sent an unreadable answer: {error}"))?;
        decode(&answer)
    }

    /** Describe the transport
     * Input
        - None (uses self)
     * Output
        - String
    */
    fn describe(&self) -> String {
        format!("broker {}", self.base)
    }
}

/** Encode a broker outcome for the wire
 * Input
    - outcome: &Outcome - outcome
 * Output
    - (u16, Value) status and body
*/
fn encode(outcome: &Outcome) -> (u16, Value) {
    match outcome {
        Ok(result) => (
            200,
            json!({"ok": true, "contract": TRANSPORT_VERSION, "result": result}),
        ),
        Err(refusal) => {
            let status = match refusal.code.as_str() {
                "UNAUTHENTICATED" | "PROOF_INVALID" | "PROOF_EXPIRED" | "PROOF_REPLAYED" => 401,
                "NOT_AN_ADMIN" | "ADMIN_PROOF_REQUIRED" => 403,
                _ => 409,
            };
            (
                status,
                json!({"ok": false, "contract": TRANSPORT_VERSION, "refusal": refusal}),
            )
        }
    }
}

/** Decode a wire answer into an outcome
 * Input
    - answer: &Value - body
 * Output
    - Result<Outcome, String>
*/
fn decode(answer: &Value) -> Result<Outcome, String> {
    if answer["ok"] == json!(true) {
        return Ok(Ok(answer["result"].clone()));
    }
    let refusal = &answer["refusal"];
    if refusal.is_object() {
        return Ok(Err(Refusal::new(
            refusal["code"].as_str().unwrap_or("ERROR"),
            refusal["message"].as_str().unwrap_or_default(),
            refusal["next"].as_str().unwrap_or_default(),
        )));
    }
    Err(format!(
        "the broker answered: {}",
        answer["error"].as_str().unwrap_or("an error")
    ))
}

/** Turn a broker that cannot open into a coded refusal, so text and JSON report the same result
 * Input
    - error: String - the opening error, "CODE: message" when it carries a code
 * Output
    - Refusal - INTEGRITY_FAILED and similar codes kept; anything else is BROKER_ERROR
*/
fn closed(error: String) -> Refusal {
    match error.split_once(": ") {
        Some((code, message))
            if !code.is_empty() && code.chars().all(|c| c.is_ascii_uppercase() || c == '_') =>
        {
            Refusal::new(
                code,
                message,
                "run 'crane validate' and restore the signed state",
            )
        }
        _ => Refusal::new("BROKER_ERROR", error, "check the broker's repository"),
    }
}

/** The transport to use: HTTP when a broker URL is given (or CRANE_NETWORK_BROKER), else local
 * Input
    - workspace: &Workspace - repository
    - broker: Option<String> - broker URL
 * Output
    - Box<dyn Transport>
*/
pub(crate) fn choose(workspace: &Workspace, broker: Option<String>) -> Box<dyn Transport> {
    match broker
        .or_else(|| std::env::var("CRANE_NETWORK_BROKER").ok())
        .filter(|url| !url.trim().is_empty() && url != "local")
    {
        Some(base) => Box::new(Http { base }),
        None => Box::new(Local {
            workspace: workspace.clone(),
        }),
    }
}

/** Call an inbox, waiting (long polling) until something is delivered or the wait ends
 * Input
    - transport: &dyn Transport - transport
    - auth: &Auth - node credential
    - body: &Value - inbox body
    - wait_ms: u64 - how long to wait
 * Output
    - Result<Outcome, String>
*/
pub(crate) fn wait_inbox(
    transport: &dyn Transport,
    auth: &Auth,
    body: &Value,
    wait_ms: u64,
) -> Result<Outcome, String> {
    let deadline = now_millis() + wait_ms.min(MAX_WAIT_MS);
    loop {
        let outcome = transport.call("inbox", auth, body)?;
        let empty = outcome
            .as_ref()
            .is_ok_and(|result| result["delivered"].as_array().is_some_and(Vec::is_empty));
        if !empty || now_millis() >= deadline {
            return Ok(outcome);
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/** Sign an admin proof for one call with this machine's signing key; only a person may
 * Input
    - workspace: &Workspace - repository
    - op: &str - operation
    - body: &Value - body
 * Output
    - Result<Auth, String>
*/
pub(crate) fn admin_auth(workspace: &Workspace, op: &str, body: &Value) -> Result<Auth, String> {
    crate::trust::require_human("crane agent (administrative control)")?;
    let identity = workspace.trust()?.require_signing_key()?;
    let signed_at = now_millis();
    let signature = identity.sign(ADMIN_DOMAIN, admin_message(op, body, signed_at).as_bytes());
    Ok(Auth::Admin {
        public_key: identity.public_hex(),
        signed_at,
        signature,
    })
}

/** Where this machine keeps a node's credential
 * Input
    - workspace: &Workspace - repository
    - node: &str - node
 * Output
    - Result<PathBuf, String>
*/
pub(crate) fn credential_path(workspace: &Workspace, node: &str) -> Result<PathBuf, String> {
    Ok(workspace
        .trust()?
        .repo_dir
        .join("network-credentials")
        .join(format!("{node}.token")))
}

/** Save a node's credential readable only by its owner
 * Input
    - path: &Path - file
    - token: &str - credential
 * Output
    - Result<(), String>
*/
pub(crate) fn save_credential(path: &Path, token: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    crate::platform::files::write_atomic(path, format!("{token}\n").as_bytes())?;
    crate::platform::files::restrict_to_owner(path)
}

/** The credential a node acts with: CRANE_NETWORK_TOKEN, CRANE_NETWORK_TOKEN_FILE, or the file this
 * machine saved when the credential was issued
 * Input
    - workspace: &Workspace - repository
    - node: &str - node
 * Output
    - Result<Auth, String>
*/
pub(crate) fn node_auth(workspace: &Workspace, node: &str) -> Result<Auth, String> {
    if let Ok(token) = std::env::var("CRANE_NETWORK_TOKEN") {
        if token.split('.').nth(1) == Some(node) {
            return Ok(Auth::Token(token.trim().to_string()));
        }
    }
    let path = match std::env::var("CRANE_NETWORK_TOKEN_FILE") {
        Ok(file) if !file.is_empty() => PathBuf::from(file),
        _ => credential_path(workspace, node)?,
    };
    let token = std::fs::read_to_string(&path).map_err(|_| {
        format!("no credential for node '{node}' on this machine; an admin issues one with 'crane agent credential {node}'")
    })?;
    Ok(Auth::Token(token.trim().to_string()))
}

/** The HTTP client: the platform's roots, or only the CA in CRANE_NETWORK_CA (a PEM file) when a
 * broker uses a private certificate
 * Input
    - None
 * Output
    - Result<ureq::Agent, String>
*/
fn agent() -> Result<ureq::Agent, String> {
    let Some(path) = std::env::var("CRANE_NETWORK_CA")
        .ok()
        .filter(|path| !path.trim().is_empty())
    else {
        return Ok(ureq::Agent::new());
    };
    use rustls_pki_types::pem::PemObject;
    let mut roots = rustls::RootCertStore::empty();
    for certificate in rustls_pki_types::CertificateDer::pem_file_iter(&path)
        .map_err(|error| format!("CRANE_NETWORK_CA {path}: {error}"))?
    {
        let certificate =
            certificate.map_err(|error| format!("CRANE_NETWORK_CA {path}: {error}"))?;
        roots
            .add(certificate)
            .map_err(|error| format!("CRANE_NETWORK_CA {path}: {error}"))?;
    }
    if roots.is_empty() {
        return Err(format!("CRANE_NETWORK_CA {path} holds no certificate"));
    }
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|error| error.to_string())?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(ureq::AgentBuilder::new()
        .tls_config(Arc::new(config))
        .build())
}

/** The broker's TLS configuration from a PEM certificate chain and private key
 * Input
    - certificate: &Path - certificate chain (PEM)
    - key: &Path - private key (PEM)
 * Output
    - Result<Arc<rustls::ServerConfig>, String>
*/
pub(crate) fn tls_config(
    certificate: &Path,
    key: &Path,
) -> Result<Arc<rustls::ServerConfig>, String> {
    use rustls_pki_types::pem::PemObject;
    let chain = rustls_pki_types::CertificateDer::pem_file_iter(certificate)
        .and_then(|items| items.collect::<Result<Vec<_>, _>>())
        .map_err(|error| format!("TLS_CERT_INVALID: {}: {error}", certificate.display()))?;
    if chain.is_empty() {
        return Err(format!(
            "TLS_CERT_INVALID: {} holds no certificate",
            certificate.display()
        ));
    }
    let key = rustls_pki_types::PrivateKeyDer::from_pem_file(key)
        .map_err(|error| format!("TLS_KEY_INVALID: {}: {error}", key.display()))?;
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|error| error.to_string())?
    .with_no_client_auth()
    .with_single_cert(chain, key)
    .map_err(|error| format!("TLS_KEY_INVALID: {error}"))?;
    Ok(Arc::new(config))
}

/** Run the broker: answer the transport on a socket until the process is stopped
 * Input
    - workspace: &Workspace - repository
    - listen: &str - address, such as 127.0.0.1:7461 (port 0 picks a free one)
    - port_file: Option<&Path> - where to write the bound address
    - tls: Option<Arc<rustls::ServerConfig>> - TLS; required on any address but loopback
 * Output
    - Result<(), String>
*/
pub(crate) fn serve(
    workspace: &Workspace,
    listen: &str,
    port_file: Option<&Path>,
    tls: Option<Arc<rustls::ServerConfig>>,
) -> Result<(), String> {
    // Fail closed before listening when the signed state does not verify
    Broker::open(workspace)?;
    let listener = TcpListener::bind(listen)
        .map_err(|error| format!("could not listen on {listen}: {error}"))?;
    let address = listener.local_addr().map_err(|error| error.to_string())?;
    if tls.is_none() && !address.ip().is_loopback() {
        return Err(format!("REMOTE_REQUIRES_TLS: {address} is reachable from other machines, and node credentials must not cross a network in the clear; pass --tls-cert FILE --tls-key FILE, or listen on 127.0.0.1"));
    }
    let scheme = if tls.is_some() { "https" } else { "http" };
    if let Some(file) = port_file {
        crate::platform::files::write_atomic(file, format!("{scheme}://{address}\n").as_bytes())?;
    }
    println!("crane network broker listening on {scheme}://{address} ({TRANSPORT_VERSION}); stop it with Ctrl+C");
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let workspace = workspace.clone();
        let tls = tls.clone();
        std::thread::spawn(move || {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
            match tls {
                Some(config) => {
                    let Ok(session) = rustls::ServerConnection::new(config) else {
                        return;
                    };
                    let _ = connection(&workspace, rustls::StreamOwned::new(session, stream));
                }
                None => {
                    let _ = connection(&workspace, stream);
                }
            }
        });
    }
    Ok(())
}

/** Answer one HTTP connection (plain or TLS)
 * Input
    - workspace: &Workspace - repository
    - stream: S - connection
 * Output
    - Result<(), String>
*/
fn connection<S: Read + Write>(workspace: &Workspace, stream: S) -> Result<(), String> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|error| error.to_string())?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let mut headers = std::collections::BTreeMap::new();
    let mut header_bytes = 0;
    loop {
        let mut header = String::new();
        let read = reader
            .read_line(&mut header)
            .map_err(|error| error.to_string())?;
        header_bytes += read;
        if read == 0 || header == "\r\n" || header == "\n" || header_bytes > 32 * 1024 {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let respond = |stream: &mut S, status: u16, body: &Value| -> Result<(), String> {
        let text = body.to_string();
        let reason = match status {
            200 => "OK",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            413 => "Payload Too Large",
            _ => "Conflict",
        };
        write!(
            stream,
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{text}",
            text.len()
        )
        .and_then(|_| stream.flush())
        .map_err(|error| error.to_string())
    };
    if length > MAX_BODY {
        return respond(
            reader.get_mut(),
            413,
            &json!({"ok": false, "error": "the request is too large"}),
        );
    }
    let mut buffer = vec![0; length];
    reader
        .read_exact(&mut buffer)
        .map_err(|error| error.to_string())?;
    if method == "GET" && path == "/v1/network/health" {
        return respond(
            reader.get_mut(),
            200,
            &json!({"ok": true, "contract": super::model::CONTRACT, "transport": TRANSPORT_VERSION}),
        );
    }
    let Some(op) = path
        .strip_prefix("/v1/network/")
        .filter(|_| method == "POST")
    else {
        return respond(
            reader.get_mut(),
            404,
            &json!({"ok": false, "error": "not found"}),
        );
    };
    if headers.get("x-crane-contract").map(String::as_str) != Some(TRANSPORT_VERSION) {
        return respond(
            reader.get_mut(),
            400,
            &json!({"ok": false, "refusal": Refusal::new("CONTRACT_MISMATCH", format!("this broker speaks {TRANSPORT_VERSION}"), "update Crane on the worker")}),
        );
    }
    let body: Value = serde_json::from_slice(&buffer).unwrap_or(Value::Null);
    let auth = if let Some(token) = headers
        .get("authorization")
        .and_then(|value| value.strip_prefix("Bearer "))
    {
        Auth::Token(token.trim().to_string())
    } else if let Some(proof) = headers
        .get("x-crane-admin")
        .and_then(|value| serde_json::from_str::<Value>(value).ok())
    {
        Auth::Admin {
            public_key: proof["public_key"].as_str().unwrap_or_default().to_string(),
            signed_at: proof["signed_at"].as_u64().unwrap_or(0),
            signature: proof["signature"].as_str().unwrap_or_default().to_string(),
        }
    } else {
        let (status, answer) = encode(&Err(Refusal::new(
            "UNAUTHENTICATED",
            "send a node credential or a signed admin proof",
            "pass the credential issued by 'crane agent credential'",
        )));
        return respond(reader.get_mut(), status, &answer);
    };
    let wait = if op == "inbox" {
        body["wait_ms"].as_u64().unwrap_or(0).min(MAX_WAIT_MS)
    } else {
        0
    };
    let deadline = now_millis() + wait;
    let outcome = loop {
        // The signed topology is read again on every call, so activation and revocation apply at once
        let outcome = match Broker::open(workspace)
            .and_then(|broker| broker.handle(op, &auth, &body, now_millis()))
        {
            Ok(outcome) => outcome,
            Err(error) => Err(closed(error)),
        };
        let empty = op == "inbox"
            && outcome
                .as_ref()
                .is_ok_and(|result| result["delivered"].as_array().is_some_and(Vec::is_empty));
        if !empty || now_millis() >= deadline {
            break outcome;
        }
        std::thread::sleep(Duration::from_millis(300));
    };
    let (status, answer) = encode(&outcome);
    respond(reader.get_mut(), status, &answer)
}
