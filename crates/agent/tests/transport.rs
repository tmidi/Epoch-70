//! Which servers the agent talks to, and what it makes of their answers. Needs no
//! local services: the servers here are loopback listeners.

// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]

use patchfleet_agent::transport::Url;
use patchfleet_agent::transport::{TransportError, check_server_url};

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
        "https://127.0.0.1:3000/behind/a/proxy",
        "https://[::1]:3000",
    ] {
        let checked = check(url).unwrap();
        assert_eq!(checked.scheme(), "https", "{url}");
    }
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

/// What the agent sends and how it takes the answer, over plain HTTP to a
/// listener: only a debug build can.
#[cfg(debug_assertions)]
mod exchange {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use p256::ecdsa::SigningKey;
    use patchfleet_agent::client::{AgentClient, ClientError, Refusal};
    use patchfleet_agent::enroll::{EnrollError, HostIdentity, enroll};
    use patchfleet_agent::state::StateDir;
    use patchfleet_agent::transport::{Url, check_server_url};
    use patchfleet_protocol::encoding::{b64url_decode, b64url_encode};
    use patchfleet_protocol::enroll::{EnrollRequest, OsInfo};
    use patchfleet_protocol::{
        Context, HEADER_HOST, HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIMESTAMP, SignedParts,
        public_key_from_sec1, public_key_to_sec1, verify,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpSocket};
    use uuid::Uuid;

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

    fn answer(status: &str, extra: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\n{extra}content-type: application/json\r\n\
             content-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn refusal(status: &str, code: &str) -> String {
        let body = format!(r#"{{"error":{{"code":"{code}","message":"SERVER-TEXT"}}}}"#);
        answer(status, "", &body)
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

    #[tokio::test]
    async fn a_redirect_is_not_followed() {
        let target = Fake::new("", vec![enrolled()]).await;
        let location = format!("location: {}\r\n", target.url.as_str());
        let redirect = answer("307 Temporary Redirect", &location, "");
        let first = Fake::new("", vec![redirect]).await;

        let error = failed_enrollment(&first.url).await;

        assert!(
            matches!(error, EnrollError::Refused(Refusal::Redirect)),
            "{error:?}"
        );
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
            (
                "418 I'm a teapot",
                "SERVER-TEXT",
                Refusal::Unexpected(418),
                "status 418",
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
        assert_eq!(messages.len(), 8, "{messages:?}");
    }

    #[tokio::test]
    async fn a_201_with_an_unusable_answer_keeps_nothing() {
        // Not a point on the curve, not base64url, and not the message at all.
        for created in [
            enrolled_with(&b64url_encode(&[4; 65])),
            enrolled_with("SERVER-TEXT"),
            answer("201 Created", "", "SERVER-TEXT"),
            answer("201 Created", "", &"x".repeat(100_000)),
        ] {
            let server = Fake::new("", vec![created]).await;
            let error = failed_enrollment(&server.url).await;
            assert!(matches!(error, EnrollError::Unusable), "{error:?}");
            assert!(error.to_string().contains("revoke"), "{error}");
        }
    }

    #[tokio::test]
    async fn the_signed_path_is_the_one_sent_behind_a_prefix() {
        let checked_in = answer("200 OK", "", r#"{"server_time":0,"protocol_version":1}"#);
        let server = Fake::new("/fleet%41/a b/", vec![enrolled(), checked_in]).await;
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
            (
                &seen[0],
                Context::Enroll,
                "/fleet%41/a%20b/agent/v1/enroll",
                None,
            ),
            (
                &seen[1],
                Context::Request,
                "/fleet%41/a%20b/agent/v1/checkin",
                Some(HOST),
            ),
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
