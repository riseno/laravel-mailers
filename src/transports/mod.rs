//! The transports, one file per service, and what they share.

#![cfg_attr(
    not(all(
        feature = "mandrill",
        feature = "mailjet",
        feature = "mailersend",
        feature = "mailtrap",
        feature = "smtp"
    )),
    allow(
        dead_code,
        reason = "the helpers serve the transports of the features turned on"
    )
)]

#[cfg(feature = "mailersend")]
pub mod mailersend;
#[cfg(feature = "mailjet")]
pub mod mailjet;
#[cfg(feature = "mailtrap")]
pub mod mailtrap;
#[cfg(feature = "mandrill")]
pub mod mandrill;
mod options;
#[cfg(feature = "smtp")]
pub(crate) mod smtp;

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use laravel::axum::body::Bytes;
use laravel::http::client::reqwest::{dns, redirect};
use laravel::http::client::{self, Client};
use laravel::mail::{Address, Email};
use laravel::queue::Refused;
use laravel::stream::StreamExt as _;
use laravel_queue::queue::delivery::Rejection;
use serde_json::{Map, Value, json};
use url::{Host, Url};

pub use options::{Category, Tracking};

/// An attachment as the services take one.
pub(crate) struct File {
    pub(crate) name: String,
    pub(crate) mime: String,
    /// The content ID of an inline image, for an email with HTML to show it in.
    pub(crate) content_id: Option<String>,
    /// The contents, in base64.
    pub(crate) content: String,
}

/// The most an email's attachments hold together, the framework's limit.
const ATTACHMENTS_LIMIT: usize = 25 * 1024 * 1024;

/// The HTTP clients of one mailer of one application, as the framework has a client for each
/// application: a pooled connection belongs to the runtime that opened it, so connections shared
/// between applications, such as parallel tests', would carry one's requests on another's
/// runtime, and wait on it or fail once it's gone.
pub(crate) struct Clients {
    /// The client the framework's own transports use: no redirects, so a key only reaches the
    /// service, and no retries of its own, so a queued email's tries are the only ones.
    pub(crate) api: Client,
    downloads: Downloads,
}

impl Clients {
    pub(crate) fn new() -> Self {
        Self {
            api: Client::for_provider(),
            downloads: Downloads::new(),
        }
    }

    /// The email's attachments and inline images. Without HTML nothing shows an inline image,
    /// so it goes as an attachment, as `Email::to_mime` does it.
    pub(crate) async fn files(&self, email: &Email) -> laravel::Result<Vec<File>> {
        let contents = self.downloads.contents(email).await?;

        Ok(email
            .attachments()
            .iter()
            .zip(contents)
            .map(|(attachment, bytes)| File {
                name: attachment.file_name().to_owned(),
                mime: attachment.mime_type().to_owned(),
                content_id: attachment
                    .content_id()
                    .filter(|_| email.html().is_some())
                    .map(str::to_owned),
                content: STANDARD.encode(bytes),
            })
            .collect())
    }
}

/// The client that downloads URL attachments. It connects only to public addresses and follows
/// at most 5 redirects, each to HTTPS and checked the same way, so an attachment's URL can't
/// reach the application's own network, such as a cloud's metadata address, and mail what it
/// finds there. It ignores `HTTPS_PROXY`, as a proxy would resolve the host instead.
pub(crate) struct Downloads(Client);

impl Downloads {
    pub(crate) fn new() -> Self {
        Self(Client::new().configure_transport(|transport| {
            transport
                .no_proxy()
                .dns_resolver(Arc::new(PublicResolver))
                .redirect(redirect::Policy::custom(|attempt| {
                    match follows(attempt.url(), attempt.previous().len()) {
                        Ok(()) => attempt.follow(),
                        Err(blocked) => attempt.error(blocked),
                    }
                }))
        }))
    }

    /// Each attachment's contents, in the email's order. None of the four services fetches a URL
    /// itself, and the framework's own MIME downloads from any address, so a URL attachment is
    /// downloaded here, within what's left of the email's 25 MiB.
    pub(crate) async fn contents(&self, email: &Email) -> laravel::Result<Vec<Bytes>> {
        let mut contents = Vec::with_capacity(email.attachments().len());
        let mut remaining = ATTACHMENTS_LIMIT;
        for attachment in email.attachments() {
            let bytes = match attachment.url() {
                Some(url) => {
                    self.download(url, attachment.file_name(), remaining)
                        .await?
                }
                None => attachment.bytes().await?,
            };
            remaining = remaining
                .checked_sub(bytes.len())
                .ok_or_else(|| too_large(attachment.file_name()))?;
            contents.push(bytes);
        }

        Ok(contents)
    }

    /// Downloads a URL attachment from a public address, stopping past `limit` bytes. Errors
    /// name the file, not the URL, whose query can hold a signature.
    async fn download(&self, url: &str, name: &str, limit: usize) -> laravel::Result<Bytes> {
        let refusal = |blocked: &Blocked| {
            refused(format!(
                "the attachment `{name}` can't be downloaded: {blocked}"
            ))
        };
        // The resolver doesn't see an IP address, so the URL's own is checked here.
        if let Err(blocked) = Url::parse(url).map_or(Ok(()), |url| follows(&url, 0)) {
            return Err(refusal(&blocked));
        }
        let response = self
            .0
            .get(url)
            .ensure_successful()
            .stream()
            .await
            .map_err(|error| match blocked(&error) {
                Some(blocked) => refusal(blocked),
                None => laravel::Error::from(error)
                    .context(format!("couldn't download the attachment `{name}`")),
            })?;
        let declared = response
            .header("content-length")
            .and_then(|length| length.parse::<usize>().ok());
        if declared.is_some_and(|length| length > limit) {
            return Err(too_large(name));
        }

        let mut contents = Vec::new();
        let mut chunks = response.chunks();
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk?;
            if contents.len() + chunk.len() > limit {
                return Err(too_large(name));
            }
            contents.extend_from_slice(&chunk);
        }

        Ok(contents.into())
    }
}

fn too_large(name: &str) -> laravel::Error {
    refused(format!(
        "the attachment `{name}` would take the email's attachments over 25 MiB: link to the file in the email instead"
    ))
}

/// What to do instead of attaching a URL on the application's own network.
const FROM_YOUR_NETWORK: &str = "attach a file from your own network with `Attachment::from_storage`, `from_path` or `from_bytes`";

/// Why an attachment's URL isn't downloaded.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Blocked(String);

/// The reason in a download's error, when the resolver or the redirect policy refused it.
fn blocked(error: &client::Error) -> Option<&Blocked> {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(error) = source {
        if let Some(blocked) = error.downcast_ref::<Blocked>() {
            return Some(blocked);
        }
        source = error.source();
    }

    None
}

/// Whether a download may go to `url` after `redirects` redirects: HTTPS, and an IP address only
/// if it's public. A host name is checked as it resolves.
fn follows(url: &Url, redirects: usize) -> Result<(), Blocked> {
    if redirects > 5 {
        return Err(Blocked(
            "it redirects more than 5 times: attach it from the URL it ends at".into(),
        ));
    }
    // The framework refuses an attachment's own URL unless it's HTTPS, so this is a redirect's.
    if url.scheme() != "https" {
        return Err(Blocked(
            "it redirects to a URL that isn't HTTPS: attach it from a URL that stays on HTTPS"
                .into(),
        ));
    }
    let ip = match url.host() {
        Some(Host::Ipv4(ip)) => IpAddr::V4(ip),
        Some(Host::Ipv6(ip)) => IpAddr::V6(ip),
        _ => return Ok(()),
    };
    if !public(ip) {
        return Err(Blocked(format!(
            "{ip} isn't a public address: {FROM_YOUR_NETWORK}"
        )));
    }

    Ok(())
}

/// Resolves a download's host, and refuses it unless every address is public, so the connection
/// goes to an address that was checked.
struct PublicResolver;

impl dns::Resolve for PublicResolver {
    fn resolve(&self, name: dns::Name) -> dns::Resolving {
        Box::pin(public_addresses(name.as_str().to_owned()))
    }
}

async fn public_addresses(
    host: String,
) -> Result<dns::Addrs, Box<dyn std::error::Error + Send + Sync>> {
    let addresses: Vec<_> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
    if let Some(address) = addresses.iter().find(|address| !public(address.ip())) {
        let ip = address.ip();
        return Err(Box::new(Blocked(format!(
            "{host} resolves to {ip}, which isn't a public address: {FROM_YOUR_NETWORK}"
        ))));
    }

    Ok(Box::new(addresses.into_iter()))
}

/// Whether an address is on the public internet: not loopback, private, link-local (such as the
/// cloud metadata address `169.254.169.254`), shared, reserved, documentation or multicast, nor
/// an IPv6 address that carries one of those IPv4 addresses.
fn public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_unspecified()
                || ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_documentation()
                || ip.is_multicast()
                || a == 0
                || a >= 240
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (b == 18 || b == 19)))
        }
        IpAddr::V6(ip) => {
            let segments = ip.segments();
            // NAT64 (`64:ff9b::/96`) and 6to4 (`2002::/16`) reach the IPv4 address they carry.
            let carried = match segments {
                [0x64, 0xff9b, 0, 0, 0, 0, high, low] => Some((high, low)),
                [0x2002, high, low, ..] => Some((high, low)),
                _ => None,
            };
            if let Some((high, low)) = carried {
                return public(IpAddr::V4(Ipv4Addr::from(
                    (u32::from(high) << 16) | u32::from(low),
                )));
            }
            !(ip.is_unspecified()
                || ip.is_loopback()
                || ip.is_multicast()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || segments[..6] == [0; 6]
                || segments[0] & 0xffc0 == 0xfec0
                || segments[..2] == [0x2001, 0xdb8])
        }
    }
}

/// An address as `{"email", "name"}`, the name left out when there's none.
pub(crate) fn address(address: &Address) -> Value {
    let mut entry = json!({ "email": address.email() });
    if let Some(name) = address.name() {
        entry["name"] = name.into();
    }

    entry
}

/// Addresses as `[{"email", "name"}]`.
pub(crate) fn addresses(list: &[Address]) -> Value {
    list.iter().map(address).collect()
}

/// Fail the send while the mailer's credential `value` is empty, naming the variable that sets it.
pub(crate) fn require(value: &str, mailer: &str, variable: &'static str) -> laravel::Result<()> {
    if value.is_empty() {
        return Err(crate::Error::NotConfigured {
            mailer: mailer.to_owned(),
            variable,
        }
        .into());
    }

    Ok(())
}

/// The email's tags as a JSON object: Laravel's tags are names and values, which these
/// services call metadata.
pub(crate) fn metadata(email: &Email) -> Map<String, Value> {
    email
        .tags()
        .iter()
        .map(|(name, value)| (name.clone(), value.clone().into()))
        .collect()
}

/// The custom headers as a JSON object.
pub(crate) fn headers(email: &Email) -> Map<String, Value> {
    email
        .headers()
        .iter()
        .map(|(name, value)| (name.clone(), value.clone().into()))
        .collect()
}

/// The email's category, which a service files under a tag, campaign or category and may put in
/// a header, so it follows the framework's rule for header text: no line breaks or other control
/// characters.
pub(crate) fn category(email: &Email) -> laravel::Result<Option<Category>> {
    let category = email.option::<Category>()?;
    if let Some(name) = category.as_ref().map(Category::name)
        && name.chars().any(|c| c.is_control() && c != '\t')
    {
        return Err(refused(format!(
            "the category `{}` can't contain line breaks or control characters: remove them",
            name.escape_debug()
        )));
    }

    Ok(category)
}

/// The single reply-to address of a service that takes one.
pub(crate) fn one_reply_to<'a>(
    email: &'a Email,
    service: &str,
) -> laravel::Result<Option<&'a Address>> {
    match email.reply_to() {
        [] => Ok(None),
        [address] => Ok(Some(address)),
        many => Err(refused(format!(
            "{service} takes one reply-to address, and the email has {}: keep one `reply_to`",
            many.len()
        ))),
    }
}

/// Refuse a template email that also has a body, as Resend does.
pub(crate) fn template_only(email: &Email, service: &str) -> laravel::Result<()> {
    if email.html().is_some() || email.text().is_some() {
        return Err(refused(format!(
            "a {service} template supplies the email's body, so the message can't set `html`, `text` or `view`: remove them, or the template"
        )));
    }

    Ok(())
}

/// The service's response, unless it repeats one of the request's `credentials`, as a proxy or
/// gateway that echoes the request can: the error then leaves the response out, so the
/// credentials stay out of it, the logs and the failed job. It retries as the status says.
pub(crate) fn screened(
    service: &str,
    response: client::Response,
    credentials: &[&str],
) -> laravel::Result<client::Response> {
    let body = response.text();
    if !credentials
        .iter()
        .any(|credential| !credential.is_empty() && body.contains(credential))
    {
        return Ok(response);
    }
    let status = response.status().as_u16();
    let message = format!(
        "{service} answered HTTP {status} with a body that repeats the request's credentials, so it's left out: check the mailer's endpoint"
    );

    Err(
        if response.successful() || client::is_permanent_status(status) {
            refused(message)
        } else {
            laravel::Error::msg(message)
        },
    )
}

/// The service's error response, carrying the response so a queued email retries a rate limit
/// or an outage and stops after any other `4xx`; `refused` stops it whatever the status.
pub(crate) fn rejection(
    service: &'static str,
    response: client::Response,
    message: String,
    refused: bool,
) -> laravel::Error {
    let rejection = Rejection::new(service, "email", response, message);
    laravel::Error::new(
        500,
        if refused {
            rejection.refused()
        } else {
            rejection
        },
    )
}

/// A message that sending again can't deliver, such as one the service refused every recipient
/// of. A queued email fails without another attempt.
pub(crate) fn refused(message: String) -> laravel::Error {
    laravel::Error::new(500, Refused::new(message))
}

/// A request that got no response, which a queued email retries.
pub(crate) fn unreachable(service: &str, error: client::Error) -> laravel::Error {
    laravel::Error::from(error).context(format!("couldn't send the email to {service}"))
}

/// The response's text, for an error without the JSON the service documents.
pub(crate) fn text(response: &client::Response) -> String {
    response.text().trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_addresses_are_downloaded_from() {
        for ip in [
            "93.184.215.14",
            "8.8.8.8",
            "100.128.0.1",
            "2606:4700::1111",
            "64:ff9b::808:808",
        ] {
            assert!(public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "0.0.0.0",
            "0.1.2.3",
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.255",
            "192.0.0.8",
            "192.0.2.1",
            "198.18.0.1",
            "203.0.113.9",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::a9fe:a9fe",
            "2002:a9fe:a9fe::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "2001:db8::1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn a_download_follows_at_most_5_redirects_each_to_https_and_a_public_address() {
        let follows = |url: &str, redirects| follows(&Url::parse(url).unwrap(), redirects);

        assert!(follows("https://cdn.example.com/a.pdf", 5).is_ok());
        assert!(follows("https://93.184.215.14/a.pdf", 1).is_ok());
        // Each refusal says what to do instead: only an internal address calls for a local file.
        let refusal = |url: &str, redirects| follows(url, redirects).unwrap_err().to_string();
        assert_eq!(
            refusal("https://cdn.example.com/a.pdf", 6),
            "it redirects more than 5 times: attach it from the URL it ends at"
        );
        assert_eq!(
            refusal("http://cdn.example.com/a.pdf", 1),
            "it redirects to a URL that isn't HTTPS: attach it from a URL that stays on HTTPS"
        );
        assert!(
            refusal("https://169.254.169.254/latest/meta-data/", 1)
                .ends_with("isn't a public address: attach a file from your own network with `Attachment::from_storage`, `from_path` or `from_bytes`")
        );
        assert!(follows("https://[::1]/", 1).is_err());
    }

    #[tokio::test]
    async fn a_name_that_resolves_to_an_internal_address_is_refused() {
        let error = public_addresses("localhost".into()).await.err().unwrap();

        assert!(error.is::<Blocked>(), "{error}");
        assert!(
            error.to_string().starts_with("localhost resolves to"),
            "{error}"
        );
    }
}
