//! One request per connection: a line of JSON, answered with one byte once the
//! running copy has taken it. No answer means it was not taken.

use std::io;
use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::time::timeout;

use crate::{Request, endpoint};

pub type Accept = dyn Fn(Request) -> bool + Send + Sync;

/// How long either side waits for the other.
const TIMEOUT: Duration = Duration::from_secs(2);

/// Longest request read. The OS caps a command line at a few megabytes.
const MAX_REQUEST: u64 = 16 * 1024 * 1024;

const TAKEN: u8 = b'+';

/// Send `request` to the copy listening in `dir`. `Ok` once it has taken it.
pub async fn send(dir: &Path, request: &Request) -> io::Result<()> {
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    timeout(TIMEOUT, async {
        let mut stream = endpoint::connect(dir).await?;
        stream.write_all(&line).await?;
        stream.flush().await?;
        match stream.read_u8().await? {
            TAKEN => Ok(()),
            other => Err(io::Error::other(format!("unexpected answer {other}"))),
        }
    })
    .await?
}

pub async fn receive(stream: impl AsyncRead + AsyncWrite + Unpin, accept: impl AsRef<Accept>) {
    match timeout(TIMEOUT, answer(stream, accept.as_ref())).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => log::warn!("request from another launch: {err}"),
        Err(_) => log::warn!("request from another launch: timed out"),
    }
}

async fn answer(stream: impl AsyncRead + AsyncWrite + Unpin, accept: &Accept) -> io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = Vec::new();
    (&mut stream)
        .take(MAX_REQUEST)
        .read_until(b'\n', &mut line)
        .await?;
    let request = serde_json::from_slice(&line)?;
    if !accept(request) {
        return Ok(());
    }
    stream.write_u8(TAKEN).await?;
    stream.flush().await?;
    // Let the other side read the answer and hang up first: closing a Windows
    // pipe can discard what was not read yet.
    let _ = stream.read_u8().await;
    Ok(())
}
