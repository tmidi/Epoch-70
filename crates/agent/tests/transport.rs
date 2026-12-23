//! Which servers the agent talks to, and what it makes of their answers. Needs no
//! local services: the servers here are loopback listeners.

// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll, ready};

use p256::ecdsa::SigningKey;
use patchfleet_agent::enroll::{EnrollError, HostIdentity, enroll};
use patchfleet_agent::state::StateDir;
use patchfleet_agent::transport::{TransportError, Url, check_server_url};
use patchfleet_protocol::encoding::b64url_encode;
use patchfleet_protocol::enroll::OsInfo;
use patchfleet_protocol::public_key_to_sec1;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;
use uuid::Uuid;

/// The check without the debug setting, in either kind of build.
fn check(url: &str) -> Result<Url, TransportError> {
    check_server_url(
        url,
        #[cfg(debug_assertions)]
        false,
    )
}

#[test]
fn https_is_accepted() {
    for url in [
        "https://patchfleet.example.com",
        "HTTPS://patchfleet.example.com:8443/",
        "https://127.0.0.1:3000/",
        "https://[::1]:3000",
    ] {
        let checked = check(url).unwrap();
        assert_eq!(checked.scheme(), "https", "{url}");
        assert_eq!(checked.path(), "/", "{url}");
    }
}

/// The API verifies the path that it routes on, so a proxy that takes a prefix away
/// would break every signature.
#[test]
fn a_path_is_refused() {
    for url in [
        "https://127.0.0.1:3000/behind/a/proxy",
        "https://patchfleet.example.com/fleet",
        "https://patchfleet.example.com/fleet/",
        "https://patchfleet.example.com//",
        "https://patchfleet.example.com/%2F",
    ] {
        let error = check(url).unwrap_err();
        assert_eq!(error, TransportError::Path, "{url}");
        let message = error.to_string();
        assert!(
            message.contains("path prefix is not supported"),
            "{message}"
        );
        assert_eq!(message.lines().count(), 1, "{message}");
    }
    // No path at all, once it is resolved.
    assert!(check("https://patchfleet.example.com/fleet/..").is_ok());
}

#[test]
fn http_is_refused_without_the_setting() {
    for url in ["http://patchfleet.example.com", "HTTP://127.0.0.1:3000"] {
        assert_eq!(check(url), Err(TransportError::NotHttps), "{url}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn http_is_accepted_with_the_setting_in_a_debug_build() {
    let url = check_server_url("http://127.0.0.1:3000", true).unwrap();
    assert_eq!(url.as_str(), "http://127.0.0.1:3000/");
    // The setting lets nothing else through.
    assert_eq!(
        check_server_url("ftp://127.0.0.1", true),
        Err(TransportError::NotHttps)
    );
}

#[test]
fn other_schemes_are_refused() {
    for url in [
        "ftp://patchfleet.example.com",
        "file:///etc/passwd",
        "ws://patchfleet.example.com",
        "wss://patchfleet.example.com",
        "unix:/run/api.sock",
        "data:text/plain,hello",
    ] {
        assert_eq!(check(url), Err(TransportError::NotHttps), "{url}");
    }
    for url in [
        "",
        "patchfleet.example.com",
        "//patchfleet.example.com",
        "https://",
    ] {
        assert_eq!(check(url), Err(TransportError::Invalid), "{url:?}");
    }
}

#[test]
fn a_url_with_a_user_a_query_or_a_fragment_is_refused() {
    for (url, refused) in [
        ("https://user@example.com", TransportError::UserInfo),
        ("https://user:hunter2@example.com", TransportError::UserInfo),
        ("https://:hunter2@example.com", TransportError::UserInfo),
        ("https://example.com/?a=1", TransportError::QueryOrFragment),
        ("https://example.com/?", TransportError::QueryOrFragment),
        ("https://example.com/#top", TransportError::QueryOrFragment),
        ("https://example.com/#", TransportError::QueryOrFragment),
    ] {
        let error = check(url).unwrap_err();
        assert_eq!(error, refused, "{url}");
        // The URL can hold a password.
        assert!(!error.to_string().contains("hunter2"), "{error}");
        assert!(!format!("{error:?}").contains("hunter2"), "{error:?}");
    }
}

const TOKEN: &str = "pfe_a-token-that-must-not-show";
const HOST: Uuid = Uuid::from_u128(0x0190163d_8694_739b_aea5_966c26f8ad91);

/// A request as it arrived.
#[derive(Clone)]
struct Received {
    /// The method, and the target as written in the request line.
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Received {
    fn header(&self, name: &str) -> &str {
        let mut values = self.headers.iter().filter(|(found, _)| found == name);
        let value = &values.next().unwrap().1;
        assert!(values.next().is_none(), "{name} is repeated");
        value
    }
}

fn answer(status: &str, extra: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\n{extra}content-type: application/json\r\n\
         content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn enrolled_with(public_key: &str) -> String {
    let body = format!(
        r#"{{"host_id":"{HOST}","tenant_id":"{HOST}","server_time":0,
        "job_signing_key":{{"id":"{HOST}","public_key":"{public_key}"}}}}"#
    );
    answer("201 Created", "", &body)
}

fn enrolled() -> String {
    let key = SigningKey::from_slice(&[7; 32]).unwrap();
    enrolled_with(&b64url_encode(&public_key_to_sec1(key.verifying_key())))
}

/// A state directory that does not exist yet, removed at the end.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        Scratch(std::env::temp_dir().join(format!("patchfleet-agent-{}", Uuid::new_v4())))
    }

    fn state(&self) -> StateDir {
        StateDir::new(&self.0)
    }

    fn is_empty(&self) -> bool {
        fs::read_dir(&self.0).unwrap().next().is_none()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn identity() -> HostIdentity {
    HostIdentity {
        hostname: "web-01".to_owned(),
        os: OsInfo {
            id: "debian".to_owned(),
            version_id: "13".to_owned(),
        },
        architecture: "x86_64".to_owned(),
    }
}

/// The error of an enrollment with `server`. Fails if anything was kept, or
/// if the error shows the token or what the server wrote.
async fn failed_enrollment(server: &Url) -> EnrollError {
    let scratch = Scratch::new();
    let error = enroll(server, TOKEN, &scratch.state(), identity())
        .await
        .unwrap_err();
    assert!(scratch.is_empty(), "{error}: something was kept");
    for text in [error.to_string(), format!("{error:?}")] {
        assert!(!text.contains("must-not-show"), "{text}");
        assert!(!text.contains("SERVER-TEXT"), "{text}");
        assert!(!text.contains('\n'), "{text}");
    }
    error
}

/// `None` until the whole request is there.
fn parse(bytes: &[u8]) -> Option<Received> {
    let end = bytes.windows(4).position(|window| window == b"\r\n\r\n")?;
    let head = String::from_utf8(bytes[..end].to_vec()).unwrap();
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next().unwrap().split(' ');
    let method = request_line.next().unwrap().to_owned();
    let target = request_line.next().unwrap().to_owned();
    let headers: Vec<_> = lines
        .map(|line| line.split_once(": ").unwrap())
        .map(|(name, value)| (name.to_ascii_lowercase(), value.to_owned()))
        .collect();
    let length: usize = headers
        .iter()
        .find(|(name, _)| name == "content-length")?
        .1
        .parse()
        .unwrap();
    let body = bytes[end + 4..].to_vec();
    (body.len() >= length).then_some(Received {
        method,
        target,
        headers,
        body,
    })
}

/// A TCP connection that keeps every byte it reads.
struct Tee {
    stream: TcpStream,
    read: Arc<Mutex<Vec<u8>>>,
}

impl AsyncRead for Tee {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut TaskContext<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buffer.filled().len();
        ready!(Pin::new(&mut self.stream).poll_read(context, buffer))?;
        let new = &buffer.filled()[before..];
        self.read.lock().unwrap().extend_from_slice(new);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Tee {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut TaskContext<'_>,
        bytes: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(context, bytes)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        context: &mut TaskContext<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(context)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        context: &mut TaskContext<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(context)
    }
}

/// Nothing of an enrollment request is in `bytes`.
#[track_caller]
fn assert_holds_no_request(bytes: &[u8]) {
    for text in [
        "must-not-show",
        "POST",
        "agent/v1",
        "web-01",
        "protocol_version",
    ] {
        let found = bytes
            .windows(text.len())
            .any(|window| window == text.as_bytes());
        assert!(!found, "{text} was received");
    }
}

#[tokio::test]
async fn https_to_a_plain_listener_sends_only_a_tls_handshake() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = check(&format!("https://{address}")).unwrap();
    let listening = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut received = Vec::new();
        // The whole first record: its header holds its length.
        while received.len() < 5
            || received.len() < 5 + usize::from(u16::from_be_bytes([received[3], received[4]]))
        {
            assert!(stream.read_buf(&mut received).await.unwrap() > 0);
        }
        // What a server without TLS says, then whatever else the client sends.
        // It may hang up first: what it sent until then is what counts.
        let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
        let _ = stream.shutdown().await;
        let _ = stream.read_to_end(&mut received).await;
        received
    });

    let error = failed_enrollment(&server).await;

    let received = listening.await.unwrap();
    // A TLS handshake record.
    assert_eq!(received[0], 0x16);
    assert_holds_no_request(&received);
    assert!(matches!(error, EnrollError::NotSent(_)), "{error:?}");
}

#[tokio::test]
async fn an_untrusted_certificate_is_refused() {
    // Signed by its own key, which no trust store holds.
    let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
    let key = PrivateKeyDer::Pkcs8(made.signing_key.serialize_der().into());
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key)
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = check(&format!("https://{address}")).unwrap();
    let raw = Arc::new(Mutex::new(Vec::new()));
    let read = raw.clone();
    let listening = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let tee = Tee { stream, read };
        // What arrives inside TLS. A client that goes on is answered like any
        // other, so that only its check of the certificate can stop it.
        let mut request = Vec::new();
        if let Ok(mut stream) = TlsAcceptor::from(Arc::new(config)).accept(tee).await {
            while parse(&request).is_none() {
                if stream.read_buf(&mut request).await.unwrap_or(0) == 0 {
                    return request;
                }
            }
            stream.write_all(enrolled().as_bytes()).await.unwrap();
            let _ = stream.shutdown().await;
        }
        request
    });
    let scratch = Scratch::new();

    let result = enroll(&server, TOKEN, &scratch.state(), identity()).await;

    let request = listening.await.unwrap();
    assert!(
        request.is_empty(),
        "the server read an HTTP request of {} bytes",
        request.len()
    );
    let raw = raw.lock().unwrap();
    assert_eq!(raw[0], 0x16);
    assert_holds_no_request(&raw);
    let error = result.unwrap_err();
    assert!(matches!(error, EnrollError::NotSent(_)), "{error:?}");
    assert!(error.to_string().contains("certificate"), "{error}");
    assert!(!error.to_string().contains("must-not-show"), "{error}");
    assert!(scratch.is_empty(), "something was kept");
}

/// What the agent sends and how it takes the answer, over plain HTTP to a
/// listener: only a debug build can.
#[cfg(debug_assertions)]
mod exchange {
    use patchfleet_agent::client::{AgentClient, ClientError, Refusal};
    use patchfleet_protocol::encoding::b64url_decode;
    use patchfleet_protocol::enroll::EnrollRequest;
    use patchfleet_protocol::{
        Context, HEADER_HOST, HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIMESTAMP, SignedParts,
        public_key_from_sec1, verify,
    };
    use tokio::net::TcpSocket;

    use super::*;

    /// A listener that answers the requests it gets with `answers`, one each, and
    /// closes without answering when there are none left.
    struct Fake {
        url: Url,
        seen: Arc<Mutex<Vec<Received>>>,
    }

    impl Fake {
        async fn new(path: &str, answers: Vec<String>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let url = check_server_url(&format!("http://{address}{path}"), true).unwrap();
            let seen = Arc::new(Mutex::new(Vec::new()));
            let record = seen.clone();
            tokio::spawn(async move {
                let mut answers = answers.into_iter();
                loop {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut bytes = Vec::new();
                    let received = loop {
                        if let Some(received) = parse(&bytes) {
                            break received;
                        }
                        let mut chunk = [0; 1024];
                        let read = stream.read(&mut chunk).await.unwrap();
                        assert!(read > 0, "the request was cut short");
                        bytes.extend_from_slice(&chunk[..read]);
                    };
                    record.lock().unwrap().push(received);
                    if let Some(answer) = answers.next() {
                        stream.write_all(answer.as_bytes()).await.unwrap();
                        stream.shutdown().await.unwrap();
                    }
                }
            });
            Fake { url, seen }
        }

        fn seen(&self) -> Vec<Received> {
            self.seen.lock().unwrap().clone()
        }
    }

    /// `answer` with `spaces` more bytes of white space behind its body.
    fn padded(answer: String, spaces: usize) -> String {
        let (_, body) = answer.split_once("\r\n\r\n").unwrap();
        let body = format!("{body}{}", " ".repeat(spaces));
        super::answer("201 Created", "", &body)
    }

    fn refusal(status: &str, code: &str) -> String {
        let body = format!(r#"{{"error":{{"code":"{code}","message":"SERVER-TEXT"}}}}"#);
        answer(status, "", &body)
    }

    #[tokio::test]
    async fn a_redirect_is_not_followed() {
        let target = Fake::new("", vec![enrolled()]).await;
        let location = format!("location: {}\r\n", target.url.as_str());
        let redirect = answer("307 Temporary Redirect", &location, "");
        let first = Fake::new("", vec![redirect]).await;

        let error = failed_enrollment(&first.url).await;

        // A redirect is not one of the API's answers: what happened is unknown.
        assert!(matches!(error, EnrollError::Unconfirmed(_)), "{error:?}");
        assert!(error.to_string().contains("redirect"), "{error}");
        assert_eq!(first.seen().len(), 1);
        assert!(target.seen().is_empty(), "the redirect was followed");
    }

    #[tokio::test]
    async fn a_lost_answer_says_that_enrollment_may_have_happened() {
        let closes = Fake::new("", Vec::new()).await;
        let failing = Fake::new("", vec![refusal("500 Internal Server Error", "internal")]).await;
        for server in [&closes, &failing] {
            let error = failed_enrollment(&server.url).await;
            assert!(matches!(error, EnrollError::Unconfirmed(_)), "{error:?}");
            let message = error.to_string();
            for expected in [
                "may or may not have happened",
                "`enroll` again",
                "new token if this one is single-use",
                "an administrator can revoke the host",
            ] {
                assert!(message.contains(expected), "{message}");
            }
            // Sent once: nothing is retried.
            assert_eq!(server.seen().len(), 1);
        }
        let status = failed_enrollment(
            &Fake::new("", vec![refusal("503 Service Unavailable", "x")])
                .await
                .url,
        )
        .await
        .to_string();
        assert!(status.contains("server error (status 503)"), "{status}");
    }

    #[tokio::test]
    async fn a_server_that_cannot_be_reached_got_nothing() {
        // Bound and never listening: a connect is refused, and as long as the
        // socket is held no other test can be given the port.
        let socket = TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let address = socket.local_addr().unwrap();
        let server = check_server_url(&format!("http://{address}"), true).unwrap();
        let error = failed_enrollment(&server).await;
        assert!(matches!(error, EnrollError::NotSent(_)), "{error:?}");
        assert!(error.to_string().contains("nothing was sent"), "{error}");
        drop(socket);
    }

    #[tokio::test]
    async fn every_refusal_has_its_own_message() {
        let mut messages = Vec::new();
        for (status, code, expected, hint) in [
            (
                "401 Unauthorized",
                "enrollment_token_invalid",
                Refusal::EnrollmentToken,
                "token is invalid",
            ),
            (
                "401 Unauthorized",
                "agent_auth_failed",
                Refusal::NotAuthentic,
                "clock is within 5 minutes",
            ),
            (
                "400 Bad Request",
                "unsupported_protocol",
                Refusal::UnsupportedProtocol,
                "protocol version",
            ),
            (
                "400 Bad Request",
                "invalid_request",
                Refusal::InvalidRequest,
                "did not understand",
            ),
            (
                "409 Conflict",
                "conflict",
                Refusal::KeyEnrolled,
                "enrolled already",
            ),
            (
                "413 Payload Too Large",
                "payload_too_large",
                Refusal::TooLarge,
                "too large",
            ),
            (
                "404 Not Found",
                "not_found",
                Refusal::WrongUrl,
                "server URL",
            ),
            (
                "405 Method Not Allowed",
                "method_not_allowed",
                Refusal::WrongUrl,
                "server URL",
            ),
        ] {
            let server = Fake::new("", vec![refusal(status, code)]).await;
            let error = failed_enrollment(&server.url).await;
            let EnrollError::Refused(refused) = &error else {
                panic!("{status}: {error:?}");
            };
            assert_eq!(*refused, expected, "{status}");
            assert!(error.to_string().contains(hint), "{error}");
            messages.push(error.to_string());
        }
        messages.dedup();
        assert_eq!(messages.len(), 7, "{messages:?}");
    }

    /// Something in front of the API can answer for it after it has enrolled the
    /// host: only the API's own refusals say that nothing happened.
    #[tokio::test]
    async fn only_the_apis_own_refusals_say_that_nothing_happened() {
        let html = "<html>SERVER-TEXT</html>";
        for (answered, hint) in [
            (answer("408 Request Timeout", "", ""), "status 408"),
            (refusal("418 I'm a teapot", "conflict"), "status 418"),
            (answer("401 Unauthorized", "", html), "status 401"),
            (refusal("401 Unauthorized", "SERVER-TEXT"), "status 401"),
            (
                refusal("409 Conflict", "enrollment_token_invalid"),
                "status 409",
            ),
            (answer("409 Conflict", "", html), "status 409"),
            (
                answer("409 Conflict", "", r#"{"error":{"code":"conflict"}}"#),
                "status 409",
            ),
            (answer("404 Not Found", "", html), "server URL"),
            (answer("301 Moved Permanently", "", html), "redirect"),
            (answer("200 OK", "", "{}"), "status 200"),
        ] {
            let server = Fake::new("", vec![answered.clone()]).await;
            let error = failed_enrollment(&server.url).await;
            assert!(
                matches!(error, EnrollError::Unconfirmed(_)),
                "{answered}: {error:?}"
            );
            let message = error.to_string();
            assert!(message.contains(hint), "{answered}: {message}");
            assert!(
                message.contains("may or may not have happened"),
                "{message}"
            );
        }
    }

    #[tokio::test]
    async fn a_201_with_an_unusable_answer_keeps_nothing() {
        // Not a point on the curve, not base64url, and not the message at all.
        for created in [
            enrolled_with(&b64url_encode(&[4; 65])),
            enrolled_with("SERVER-TEXT"),
            answer("201 Created", "", "SERVER-TEXT"),
            // A good answer, but for its size: without the limit on how much
            // is read, this one would enroll the host.
            padded(enrolled(), 64 * 1024),
        ] {
            let server = Fake::new("", vec![created]).await;
            let error = failed_enrollment(&server.url).await;
            assert!(matches!(error, EnrollError::Unusable), "{error:?}");
            assert!(error.to_string().contains("revoke"), "{error}");
        }
    }

    #[tokio::test]
    async fn the_signed_path_is_the_one_sent() {
        for path in ["", "/"] {
            assert_signed_path_is_sent(path).await;
        }
    }

    /// Enrolls and checks in at a server whose URL ends with `path`.
    async fn assert_signed_path_is_sent(path: &str) {
        let checked_in = answer("200 OK", "", r#"{"server_time":0,"protocol_version":1}"#);
        let server = Fake::new(path, vec![enrolled(), checked_in]).await;
        let scratch = Scratch::new();
        enroll(&server.url, TOKEN, &scratch.state(), identity())
            .await
            .unwrap();
        AgentClient::from_state_allowing_insecure_http(&scratch.state())
            .unwrap()
            .checkin()
            .await
            .unwrap();

        let seen = server.seen();
        assert_eq!(seen.len(), 2);
        let body: EnrollRequest = serde_json::from_slice(&seen[0].body).unwrap();
        let key = public_key_from_sec1(&b64url_decode(&body.public_key).unwrap()).unwrap();
        for (request, context, target, host) in [
            (&seen[0], Context::Enroll, "/agent/v1/enroll", None),
            (&seen[1], Context::Request, "/agent/v1/checkin", Some(HOST)),
        ] {
            assert_eq!(request.method, "POST");
            assert_eq!(request.target, target);
            assert_eq!(request.header("content-type"), "application/json");
            let parts = SignedParts {
                method: &request.method,
                path_and_query: &request.target,
                timestamp: request.header(HEADER_TIMESTAMP).parse().unwrap(),
                nonce: &b64url_decode(request.header(HEADER_NONCE)).unwrap(),
                host_id: host,
                body: &request.body,
            };
            let signature = b64url_decode(request.header(HEADER_SIGNATURE)).unwrap();
            assert_eq!(
                verify(&key, context, &parts, &signature),
                Ok(()),
                "{target}"
            );
        }
        assert_eq!(seen[1].header(HEADER_HOST), HOST.to_string());
    }

    #[tokio::test]
    async fn a_server_with_a_path_in_the_state_is_refused() {
        let server = Fake::new("", vec![enrolled()]).await;
        let scratch = Scratch::new();
        enroll(&server.url, TOKEN, &scratch.state(), identity())
            .await
            .unwrap();
        let file = scratch.0.join("host.json");
        let mut host: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        host["server"] = format!("{}fleet", server.url).into();
        fs::write(&file, host.to_string()).unwrap();

        let error = AgentClient::from_state_allowing_insecure_http(&scratch.state()).unwrap_err();
        assert!(
            matches!(error, ClientError::Transport(TransportError::Path)),
            "{error:?}"
        );
        assert_eq!(server.seen().len(), 1);
    }

    #[tokio::test]
    async fn an_http_server_in_the_state_needs_the_setting() {
        let server = Fake::new("", vec![enrolled()]).await;
        let scratch = Scratch::new();
        enroll(&server.url, TOKEN, &scratch.state(), identity())
            .await
            .unwrap();
        assert!(matches!(
            AgentClient::from_state(&scratch.state()),
            Err(ClientError::Transport(_))
        ));
        assert_eq!(server.seen().len(), 1);
    }
}
