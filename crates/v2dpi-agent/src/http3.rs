//! Send one authenticated HTTP/3 GET to the isolated UDP ingress. The dial
//! address is always loopback; the target URL supplies TLS SNI and :authority.
use anyhow::{Context, Result};
use quinn::{crypto::rustls::QuicClientConfig, ClientConfig, Endpoint};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use url::{Host, Url};

pub fn status(url: &Url, input: u16, timeout: Duration) -> Result<u16> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        tokio::time::timeout(timeout, request(url, input))
            .await
            .context("Истекло время ожидания HTTP/3")?
    })
}

async fn request(url: &Url, input: u16) -> Result<u16> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_root_certificates(roots)
    .with_no_client_auth();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let mut endpoint = Endpoint::client(SocketAddr::from(([127, 0, 0, 1], 0)))?;
    endpoint.set_default_client_config(ClientConfig::new(Arc::new(QuicClientConfig::try_from(
        tls,
    )?)));
    let name = match url.host().context("Нет имени сайта")? {
        Host::Ipv6(addr) => addr.to_string(),
        host => host.to_string(),
    };
    let conn = endpoint
        .connect(SocketAddr::from(([127, 0, 0, 1], input)), &name)?
        .await?;
    let (mut driver, mut client) = h3::client::new(h3_quinn::Connection::new(conn)).await?;
    let driver_task =
        tokio::spawn(async move { std::future::poll_fn(|cx| driver.poll_close(cx)).await });
    let uri = &url[..url::Position::AfterQuery];
    let mut stream = client
        .send_request(http::Request::get(uri).body(())?)
        .await?;
    stream.finish().await?;
    let status = stream.recv_response().await?.status().as_u16();
    driver_task.abort();
    Ok(status)
}
