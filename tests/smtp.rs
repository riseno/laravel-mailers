//! The SMTP transport, against servers scripted here, which every run has, and against Mailpit
//! when `TEST_MAILPIT_SMTP` (`host:port`) and `TEST_MAILPIT_API` (its HTTP origin) name one, as
//! CI starts it: logins checked against `ada:lovelace-1815`, also in plain text, and STARTTLS on
//! a certificate of its own, which nothing trusts.

#![cfg(feature = "smtp")]

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use laravel::http::client;
use laravel::mail::{self, Attachment, Message, SentMessage};
use laravel::stream::{self, StreamExt as _};
use laravel_mailers::refused;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpListener;

const PASSWORD: &str = "lovelace-1815";

/// `MAIL_*` variables for the server at `address`, `host:port`, without encryption, unless
/// `extra` sets it, or any other.
fn server_env(
    address: &str,
    extra: &[(&'static str, &'static str)],
) -> Vec<(&'static str, String)> {
    let (host, port) = address.rsplit_once(':').expect("the address is host:port");
    let mut env = vec![
        ("MAIL_HOST", host.to_owned()),
        ("MAIL_PORT", port.to_owned()),
        ("MAIL_ENCRYPTION", "none".to_owned()),
    ];
    for (name, value) in extra {
        env.retain(|(set, _)| set != name);
        env.push((name, (*value).to_owned()));
    }
    env
}

/// This machine's address on `port`.
fn local(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

/// Runs `test` in an application with these variables.
async fn with_app<T>(env: &[(&'static str, String)], test: impl AsyncFnOnce() -> T) -> T {
    let env: Vec<(&str, &str)> = env
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    common::app(&env).scope(test).await
}

async fn send(message: Message) -> laravel::Result<SentMessage> {
    mail::mailer("smtp")
        .to(("ada@example.com", "Ada Lovelace"))
        .send(message)
        .await
}

fn hello() -> Message {
    Message::new().subject("Hello").text("Hi Ada.")
}

/// The error, which must say `says` and never show the password, alone or in base64.
fn failure(sent: laravel::Result<SentMessage>, says: &str) -> laravel::Error {
    let error = sent.expect_err("the send fails");
    let shown = format!("{error:#} {error:?}");
    assert!(shown.contains(says), "{shown}");
    // As `AUTH LOGIN` and `AUTH PLAIN` send it.
    let login = STANDARD.encode(PASSWORD);
    let plain = STANDARD.encode(format!("\0ada\0{PASSWORD}"));
    for secret in [PASSWORD, login.trim_end_matches('='), &plain] {
        assert!(!shown.contains(secret), "{shown}");
    }
    error
}

/// A server scripted here: its port, how many connections it took, and every line it read.
struct Scripted {
    port: u16,
    connections: Arc<AtomicUsize>,
    lines: Arc<Mutex<Vec<String>>>,
}

/// A server on a free port of this machine that greets, offers `AUTH PLAIN LOGIN`, takes the
/// message after `DATA` whole, and answers other commands as `answer` says, or `250 OK`.
async fn scripted(answer: fn(&str) -> Option<String>) -> Scripted {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = Scripted {
        port: listener.local_addr().unwrap().port(),
        connections: Arc::default(),
        lines: Arc::default(),
    };
    let (connections, read_lines) = (Arc::clone(&server.connections), Arc::clone(&server.lines));
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            connections.fetch_add(1, Ordering::SeqCst);
            let read_lines = Arc::clone(&read_lines);
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut lines = BufReader::new(read).lines();
                let mut data = false;
                let mut reply = "220 scripted ESMTP".to_owned();
                loop {
                    if write
                        .write_all(format!("{reply}\r\n").as_bytes())
                        .await
                        .is_err()
                    {
                        return;
                    }
                    reply = loop {
                        let Ok(Some(line)) = lines.next_line().await else {
                            return;
                        };
                        read_lines.lock().unwrap().push(line.clone());
                        if data {
                            if line == "." {
                                data = false;
                                break "250 2.0.0 queued".into();
                            }
                        } else if let Some(reply) = answer(&line) {
                            break reply;
                        } else if line.starts_with("EHLO") {
                            break "250-scripted\r\n250 AUTH PLAIN LOGIN".into();
                        } else if line == "DATA" {
                            data = true;
                            break "354 go ahead".into();
                        } else {
                            break "250 OK".into();
                        }
                    };
                }
            });
        }
    });

    server
}

/// A port nothing listens on.
async fn closed_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

#[tokio::test]
async fn a_mailer_without_a_host_says_which_variable_to_set() {
    common::app(&[])
        .scope(async || {
            let error = failure(
                send(hello()).await,
                "the `smtp` mailer can't send until MAIL_HOST is set",
            );
            assert!(!refused(&error));
        })
        .await;
}

/// Sends one after another share a connection, and sends at once each get their own, which go
/// back to be kept. Each returns its `Message-ID`, the email's ID at the sender's domain.
#[tokio::test]
async fn connections_are_kept_for_the_next_send() {
    let server = scripted(|_| None).await;
    let connections = &server.connections;
    with_app(&server_env(&local(server.port), &[]), async || {
        for _ in 0..3 {
            let sent = send(hello()).await.unwrap();
            assert!(sent.id().unwrap().ends_with("@example.com"), "{sent:?}");
        }
        assert_eq!(connections.load(Ordering::SeqCst), 1);

        let sent: Vec<_> = stream::iter(0..8)
            .map(|_| send(hello()))
            .buffer_unordered(8)
            .collect()
            .await;
        assert!(sent.iter().all(Result::is_ok), "{sent:?}");
        let opened = connections.load(Ordering::SeqCst);
        assert!((2..=8).contains(&opened), "{opened}");
        send(hello()).await.unwrap();
        assert_eq!(connections.load(Ordering::SeqCst), opened);
    })
    .await;
}

/// Bcc goes in the envelope, and never in the message the recipients get.
#[tokio::test]
async fn bcc_recipients_stay_out_of_the_message() {
    let server = scripted(|_| None).await;
    with_app(&server_env(&local(server.port), &[]), async || {
        mail::mailer("smtp")
            .to("ada@example.com")
            .bcc("audit@example.com")
            .send(hello())
            .await
            .unwrap();
    })
    .await;

    let lines = server.lines.lock().unwrap();
    assert!(
        lines
            .iter()
            .any(|line| line == "RCPT TO:<audit@example.com>"),
        "{lines:?}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.to_ascii_lowercase().starts_with("bcc:")),
        "{lines:?}"
    );
}

/// A server or proxy that echoes the login would carry the password into the error, the logs
/// and the failed job.
#[tokio::test]
async fn a_reply_that_repeats_the_login_leaves_it_out() {
    let server = scripted(|line| {
        line.starts_with("AUTH")
            .then(|| format!("535 5.7.8 Authentication failed for {line}"))
    })
    .await;
    let env = server_env(
        &local(server.port),
        &[("MAIL_USERNAME", "ada"), ("MAIL_PASSWORD", PASSWORD)],
    );
    with_app(&env, async || {
        let error = failure(
            send(hello()).await,
            "refused the login (535 its answer repeats the password, so it's left out): check MAIL_USERNAME and MAIL_PASSWORD",
        );
        assert!(refused(&error));
    })
    .await;
}

#[tokio::test]
async fn a_server_that_cant_be_reached_says_what_to_check() {
    let port = closed_port().await;
    with_app(&server_env(&local(port), &[]), async || {
        let error = failure(
            send(hello()).await,
            &format!("couldn't reach 127.0.0.1:{port} ("),
        );
        assert!(
            format!("{error:#}").contains("check MAIL_HOST and MAIL_PORT"),
            "{error:#}"
        );
        assert!(!refused(&error));
    })
    .await;
}

/// STARTTLS to a server that expects TLS from the start waits on a greeting that never comes.
#[tokio::test]
async fn a_server_that_never_answers_times_out_with_what_to_try() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });
    let env = server_env(
        &local(port),
        &[("MAIL_ENCRYPTION", "starttls"), ("MAIL_TIMEOUT", "1")],
    );
    with_app(&env, async || {
        let error = failure(
            send(hello()).await,
            "didn't finish the send within 1s: if it expects TLS from the start (usually port 465), set MAIL_ENCRYPTION=tls",
        );
        assert!(!refused(&error));
    })
    .await;
}

#[tokio::test]
async fn a_server_without_starttls_says_what_to_set() {
    let server = scripted(|_| None).await;
    with_app(&server_env(&local(server.port), &[("MAIL_ENCRYPTION", "starttls")]), async || {
        let error = failure(
            send(hello()).await,
            &format!("127.0.0.1:{} doesn't offer STARTTLS: for a local server such as Mailpit, set MAIL_ENCRYPTION=none", server.port),
        );
        assert!(!refused(&error));
    })
    .await;
}

/// As with the services' transports, a URL attachment comes only from the public internet: the
/// framework's own MIME would download the cloud's metadata here and mail it.
#[tokio::test]
async fn a_url_attachment_on_an_internal_address_isnt_downloaded() {
    let port = closed_port().await;
    with_app(&server_env(&local(port), &[]), async || {
        let http = client::fake().with("*", client::response().body("AccessKeyId=ASIA-internal"));
        let message = hello().attach(Attachment::from_url(
            "https://169.254.169.254/latest/meta-data/iam/security-credentials/role",
        ));

        let error = failure(send(message).await, "isn't a public address");
        assert!(refused(&error));
        assert!(http.sent().is_empty());
    })
    .await;
}

/// Mailpit's SMTP host and port, and its API's origin, when the run has one.
fn mailpit() -> Option<(String, String)> {
    let found = std::env::var("TEST_MAILPIT_SMTP")
        .ok()
        .zip(std::env::var("TEST_MAILPIT_API").ok());
    if found.is_none() {
        eprintln!("no Mailpit: set TEST_MAILPIT_SMTP and TEST_MAILPIT_API to run this test");
    }
    found
}

/// The variables for Mailpit, with its login unless `extra` replaces it.
fn mailpit_env(smtp: &str, extra: &[(&'static str, &'static str)]) -> Vec<(&'static str, String)> {
    let mut env = vec![("MAIL_USERNAME", "ada"), ("MAIL_PASSWORD", PASSWORD)];
    env.extend_from_slice(extra);
    server_env(smtp, &env)
}

/// The message Mailpit took with this `Message-ID`, as its API has it.
async fn received(api: &str, id: &str) -> Value {
    let found: Value = client::get(format!("{api}/api/v1/search"))
        .query(&[("query", format!("message-id:\"{id}\""))])
        .await
        .unwrap()
        .json()
        .unwrap();
    let [summary] = found["messages"].as_array().unwrap().as_slice() else {
        panic!("Mailpit took {id} once: {found}");
    };
    client::get(format!(
        "{api}/api/v1/message/{}",
        summary["ID"].as_str().unwrap()
    ))
    .await
    .unwrap()
    .json()
    .unwrap()
}

/// What a recipient sees: the sender, reply-to, recipients, subject, both bodies and the custom
/// header, with Bcc only in the envelope.
#[tokio::test]
async fn mailpit_takes_an_email_in_plain_text_after_a_login() {
    let Some((smtp, api)) = mailpit() else { return };
    with_app(&mailpit_env(&smtp, &[]), async || {
        let sent = mail::mailer("smtp")
            .to(("ada@example.com", "Ada Lovelace"))
            .cc("charles@example.com")
            .bcc("audit@example.com")
            .send(
                Message::new()
                    .from(("shop@example.com", "Acme Shop"))
                    .reply_to("support@example.com")
                    .subject("Your order shipped")
                    .html("<p>Order 1042 is on its way.</p>")
                    .text("Order 1042 is on its way.")
                    .header("X-Order", "1042"),
            )
            .await
            .unwrap();

        let id = sent.id().unwrap();
        assert!(id.ends_with("@example.com"), "{id}");
        let message = received(&api, id).await;
        assert_eq!(message["From"]["Address"], "shop@example.com");
        assert_eq!(message["From"]["Name"], "Acme Shop");
        assert_eq!(message["To"][0]["Name"], "Ada Lovelace");
        assert_eq!(message["Cc"][0]["Address"], "charles@example.com");
        assert_eq!(message["Bcc"][0]["Address"], "audit@example.com");
        assert_eq!(message["ReplyTo"][0]["Address"], "support@example.com");
        assert_eq!(message["Subject"], "Your order shipped");
        assert_eq!(
            message["Text"].as_str().unwrap().trim(),
            "Order 1042 is on its way."
        );
        assert!(
            message["HTML"]
                .as_str()
                .unwrap()
                .contains("<p>Order 1042 is on its way.</p>")
        );

        let headers: Value = client::get(format!(
            "{api}/api/v1/message/{}/headers",
            message["ID"].as_str().unwrap()
        ))
        .await
        .unwrap()
        .json()
        .unwrap();
        assert_eq!(headers["X-Order"][0], "1042");
    })
    .await;
}

#[tokio::test]
async fn attachments_and_inline_images_arrive_as_they_were() {
    let Some((smtp, api)) = mailpit() else { return };
    with_app(&mailpit_env(&smtp, &[]), async || {
        let pdf = b"%PDF-1.4 invoice".to_vec();
        let sent = send(
            Message::new()
                .subject("Your invoice")
                .html(r#"<p>Thanks!</p><img src="cid:logo">"#)
                .attach(Attachment::from_bytes(pdf.clone(), "invoice.pdf"))
                .embed(
                    "logo",
                    Attachment::from_bytes(b"\x89PNG".to_vec(), "logo.png"),
                ),
        )
        .await
        .unwrap();

        let message = received(&api, sent.id().unwrap()).await;
        let attachment = &message["Attachments"][0];
        assert_eq!(attachment["FileName"], "invoice.pdf");
        assert_eq!(attachment["ContentType"], "application/pdf");
        assert_eq!(message["Inline"][0]["ContentID"], "logo");
        let part = client::get(format!(
            "{api}/api/v1/message/{}/part/{}",
            message["ID"].as_str().unwrap(),
            attachment["PartID"].as_str().unwrap()
        ))
        .await
        .unwrap();
        assert_eq!(part.bytes().as_ref(), pdf.as_slice());
    })
    .await;
}

#[tokio::test]
async fn a_wrong_password_is_refused_without_showing_it() {
    let Some((smtp, _)) = mailpit() else { return };
    let env = mailpit_env(&smtp, &[("MAIL_PASSWORD", "lovelace-1816")]);
    with_app(&env, async || {
        let error = failure(
            send(hello()).await,
            "refused the login (535 5.7.8 Authentication credentials invalid): check MAIL_USERNAME and MAIL_PASSWORD",
        );
        assert!(refused(&error));
        assert!(!format!("{error:#} {error:?}").contains("lovelace-1816"));
    })
    .await;
}

#[tokio::test]
async fn a_server_that_wants_a_login_says_what_to_set() {
    let Some((smtp, _)) = mailpit() else { return };
    let env = mailpit_env(
        &smtp,
        &[("MAIL_USERNAME", "null"), ("MAIL_PASSWORD", "null")],
    );
    with_app(&env, async || {
        let error = failure(
            send(hello()).await,
            "takes email only after a login (530 5.7.0 Authentication required): set MAIL_USERNAME and MAIL_PASSWORD",
        );
        assert!(refused(&error));
    })
    .await;
}

/// The connection upgrades, and the certificate is checked: Mailpit's own isn't trusted, so
/// nothing is sent, not even the login.
#[tokio::test]
async fn starttls_checks_the_servers_certificate() {
    let Some((smtp, _)) = mailpit() else { return };
    with_app(&mailpit_env(&smtp, &[("MAIL_ENCRYPTION", "starttls")]), async || {
        let error = failure(send(hello()).await, "isn't trusted (");
        assert!(
            format!("{error:#}").contains("set MAIL_HOST to a name on the server's certificate, or have this machine trust the authority that signed it"),
            "{error:#}"
        );
        assert!(!refused(&error));
    })
    .await;
}

/// TLS from the start, to a port that starts in plain text, as `MAIL_ENCRYPTION=tls` on 587
/// does when it comes from a Laravel PHP application.
#[tokio::test]
async fn tls_on_a_plain_text_port_says_to_set_starttls() {
    let Some((smtp, _)) = mailpit() else { return };
    with_app(&mailpit_env(&smtp, &[("MAIL_ENCRYPTION", "tls")]), async || {
        let error = failure(
            send(hello()).await,
            "didn't answer with TLS (",
        );
        assert!(
            format!("{error:#}").contains("if it starts in plain text (usually port 587 or 25), set MAIL_ENCRYPTION=starttls"),
            "{error:#}"
        );
        assert!(!refused(&error));
    })
    .await;
}

/// Many sends at once, as a busy queue worker makes them, each arrive once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_sends_at_once_each_arrive_once() {
    let Some((smtp, api)) = mailpit() else { return };
    with_app(&mailpit_env(&smtp, &[]), async || {
        let sent: Vec<_> = stream::iter(0..24)
            .map(|n| send(Message::new().subject(format!("Burst {n}")).text("Hi.")))
            .buffer_unordered(24)
            .collect()
            .await;

        for sent in sent {
            let id = sent.unwrap().id().unwrap().to_owned();
            received(&api, &id).await;
        }
    })
    .await;
}
