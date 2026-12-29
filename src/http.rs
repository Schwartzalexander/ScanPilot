//! Run model HTTP futures synchronously while remaining interruptible during network I/O.
use anyhow::{Context, Result, ensure};
use std::{
    future::Future,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

pub(crate) fn cancellable<T>(
    cancelled: &AtomicBool,
    request: impl Future<Output = Result<T>>,
) -> Result<T> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("Create model HTTP runtime")?;
    runtime.block_on(async {
        let mut request = std::pin::pin!(request);
        loop {
            ensure!(
                !cancelled.load(Ordering::Acquire),
                "Model request cancelled"
            );
            match tokio::time::timeout(Duration::from_millis(40), &mut request).await {
                Ok(result) => return result,
                Err(_) => continue,
            }
        }
    })
    // Dropping the future/runtime cancels the HTTP operation, not just its consumer.
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, mpsc},
        time::Instant,
    };

    #[test]
    fn cancellation_closes_connections_waiting_for_headers_or_body() -> Result<()> {
        for body_started in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let url = format!("http://{}", listener.local_addr()?);
            let cancelled = Arc::new(AtomicBool::new(false));
            let cancel = cancelled.clone();
            let (received, ready) = mpsc::channel();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut headers = Vec::new();
                while !headers.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    headers.extend_from_slice(&byte);
                }
                if body_started {
                    stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\npartial")
                        .unwrap();
                    ready.recv_timeout(Duration::from_secs(3)).unwrap();
                }
                cancel.store(true, Ordering::Release);
                // Cancellation must drop the connection, not leave a detached blocking request.
                stream.read(&mut [0])
            });
            let request = reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(30))
                .build()?
                .get(url);
            let started = Instant::now();
            let result = cancellable(&cancelled, async {
                let mut response = request.send().await?;
                while response.chunk().await?.is_some() {
                    let _ = received.send(());
                }
                Ok(())
            });
            let closed = server.join().unwrap();
            assert!(result.unwrap_err().to_string().contains("cancelled"));
            assert!(started.elapsed() < Duration::from_secs(3));
            assert!(
                matches!(closed, Ok(0))
                    || closed.is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionReset)
            );
        }
        Ok(())
    }
}
