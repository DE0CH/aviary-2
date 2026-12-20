use std::net::SocketAddr;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tracing::{info, warn};

use crate::GatewayState;

fn host_matches_pattern(host: &str, pattern: &str) -> bool {
    let h = host.to_ascii_lowercase();
    let p = pattern.to_ascii_lowercase();
    if let Some(suffix) = p.strip_prefix("*.") {
        h == suffix || h.ends_with(&format!(".{suffix}"))
    } else {
        h == p
    }
}

fn extract_proxy_jwt(header_val: &str) -> Option<String> {
    let trimmed = header_val.trim();
    if let Some(bearer) = trimmed.strip_prefix("Bearer ") {
        return Some(bearer.trim().to_string());
    }
    if let Some(basic) = trimmed.strip_prefix("Basic ") {
        let decoded = STANDARD.decode(basic.trim()).ok()?;
        let text = String::from_utf8(decoded).ok()?;
        let (_user, pass) = text.split_once(':')?;
        if !pass.is_empty() {
            return Some(pass.to_string());
        }
    }
    None
}

/// Authenticated, strictly allowlisted HTTP CONNECT tunnel server for sandboxes.
/// Enables harnesses like Antigravity (`agy`) to talk TLS/HTTP2/gRPC to allowlisted
/// hosts (e.g. `*.googleapis.com`) through `aviary-gateway` without direct internet access.
pub async fn serve_connect_proxy(bind_addr: SocketAddr, state: GatewayState) -> anyhow::Result<()> {
    let listener = TcpListener::bind(bind_addr).await?;
    info!(%bind_addr, "aviary-gateway authenticated CONNECT proxy listening");

    loop {
        let (stream, peer) = listener.accept().await?;
        let st = state.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_connect_client(stream, st).await {
                warn!(%peer, error = %e, "CONNECT proxy connection ended with error");
            }
        });
    }
}

async fn handle_connect_client(stream: TcpStream, state: GatewayState) -> anyhow::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).await? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 || !parts[0].eq_ignore_ascii_case("CONNECT") {
        let mut s = reader.into_inner();
        let _ = s
            .write_all(b"HTTP/1.1 405 Method Not Allowed\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    }
    let authority = parts[1].to_string();

    let mut proxy_auth: Option<String> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).await? == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':')
            && k.eq_ignore_ascii_case("proxy-authorization")
        {
            proxy_auth = Some(v.trim().to_string());
        }
    }

    let mut client_stream = reader.into_inner();

    let Some(token) = proxy_auth.as_deref().and_then(extract_proxy_jwt) else {
        let _ = client_stream
            .write_all(
                b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"aviary-gateway\"\r\nConnection: close\r\n\r\n",
            )
            .await;
        return Ok(());
    };

    let claims = match state.verify_sandbox_token(&token).await {
        Ok(c) => c,
        Err(msg) => {
            warn!(error = %msg, "CONNECT proxy rejected invalid sandbox token");
            let _ = client_stream
                .write_all(
                    b"HTTP/1.1 407 Proxy Authentication Required\r\nConnection: close\r\n\r\n",
                )
                .await;
            return Ok(());
        }
    };

    if !state
        .check_liveness(claims.sandbox_id)
        .await
        .unwrap_or(false)
    {
        let _ = client_stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    }

    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h.trim_matches(['[', ']']), p.parse::<u16>().unwrap_or(443)),
        None => (authority.as_str(), 443),
    };

    // Only allow port 443 and explicitly allowlisted host patterns
    let allowed = port == 443
        && state
            .allowed_connect_hosts()
            .iter()
            .any(|pat| host_matches_pattern(host, pat));

    if !allowed {
        warn!(
            sandbox_id = %claims.sandbox_id,
            %host,
            port,
            "CONNECT proxy blocked non-allowlisted host"
        );
        let _ = client_stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    }

    let mut upstream = match TcpStream::connect((host, port)).await {
        Ok(s) => s,
        Err(e) => {
            warn!(%host, port, error = %e, "CONNECT upstream dial failed");
            let _ = client_stream
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        }
    };

    client_stream
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;

    info!(
        sandbox_id = %claims.sandbox_id,
        %host,
        port,
        "established allowlisted CONNECT tunnel"
    );

    let _ = tokio::io::copy_bidirectional(&mut client_stream, &mut upstream).await;
    Ok(())
}
