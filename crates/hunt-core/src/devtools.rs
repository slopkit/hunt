//! A DevTools connection of Hunt's own, next to the one the Browser Adapter has.

use std::sync::Arc;
use std::time::Duration;

pub(crate) type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Longest the browser may take to do what it is told.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(10);

/// Connects to a browser's DevTools WebSocket.
pub(crate) async fn connect(url: &str) -> Result<Socket, String> {
    let connector = url.starts_with("wss:").then(tls).transpose()?;
    let (socket, _) = tokio::time::timeout(
        TIMEOUT,
        tokio_tungstenite::connect_async_tls_with_config(url, None, false, connector),
    )
    .await
    .map_err(|_| "connecting to the browser's DevTools timed out".to_string())?
    .map_err(|e| format!("cannot connect to the browser's DevTools: {e}"))?;
    Ok(socket)
}

fn tls() -> Result<tokio_tungstenite::Connector, String> {
    let config = crate::tls::client_config(Vec::new()).map_err(|e| format!("{e:#}"))?;
    Ok(tokio_tungstenite::Connector::Rustls(Arc::new(config)))
}
