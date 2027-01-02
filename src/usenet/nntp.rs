use super::providers::{Provider, ProviderFile};
use super::yenc::{self, Article};
use anyhow::{Context, Result, bail, ensure};
use futures::{FutureExt, StreamExt, stream::FuturesUnordered};
use std::{
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
    sync::{Semaphore, oneshot},
    time::{Instant, sleep_until, timeout},
};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, RootCertStore, pki_types::ServerName},
};

trait Socket: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Socket for T {}
type Conn = BufReader<Box<dyn Socket>>;
#[cfg(test)]
pub type Mock = tokio::sync::mpsc::UnboundedSender<tokio::io::DuplexStream>;
struct Pool {
    #[cfg(test)]
    mock: Option<Mock>,
    backup: bool,
    p: Provider,
    slots: Semaphore,
    idle: Mutex<Vec<Conn>>,
    stats: Mutex<Stats>,
}
#[derive(Default)]
struct Stats {
    ewma_ms: Option<f64>,
    successes: u64,
    failures: u64,
    consecutive: u32,
    retry_at: Option<Instant>,
}
// Shared futures need cloneable errors. Keep the 430 distinction across waiters.
#[derive(Clone, Debug)]
pub(super) struct ArticleError {
    pub missing: bool,
    detail: String,
}
impl std::fmt::Display for ArticleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}
impl std::error::Error for ArticleError {}

type Flight = futures::future::WeakShared<futures::future::BoxFuture<'static, Result<(Article, usize), ArticleError>>>;
static TLS: LazyLock<Arc<ClientConfig>> = LazyLock::new(|| {
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[allow(deprecated)]
    let cfg = ClientConfig::builder_with_provider(Arc::new(tokio_rustls::rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("ring supports default TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(cfg)
});
impl Stats {
    fn record(&mut self, elapsed: Duration, result: &Result<Article>) {
        if result.as_ref().is_err_and(|e| e.is::<Missing>()) {
            return;
        }
        let ms = elapsed.as_secs_f64() * 1000.;
        self.ewma_ms = Some(self.ewma_ms.map_or(ms, |old| old * 0.8 + ms * 0.2));
        match result {
            Ok(_) => self.successes += 1,
            Err(_) => self.failures += 1,
        }
        if result.is_ok() {
            self.consecutive = 0;
            self.retry_at = None;
        } else {
            self.consecutive += 1;
            if self.consecutive >= 3 {
                self.retry_at = Some(Instant::now() + Duration::from_secs(5));
            }
        }
    }
}
#[derive(Debug)]
struct Missing;
impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NNTP 430 article missing")
    }
}
impl std::error::Error for Missing {}
pub struct Client {
    hedge: Option<Duration>,
    flights: Mutex<std::collections::HashMap<String, Flight>>,
    pools: Arc<Vec<Pool>>,
}
const LIMIT: Duration = Duration::from_secs(8);

const BODY_IDLE: Duration = Duration::from_secs(15);
const BODY_LIMIT: Duration = Duration::from_secs(60);

async fn line(c: &mut Conn, v: &mut Vec<u8>) -> Result<()> {
    v.clear();
    loop {
        // Reset the idle timer on incoming bytes, even within a partial line.
        if c.buffer().is_empty() {
            timeout(BODY_IDLE, c.fill_buf()).await.context("NNTP read idle timeout")??;
        }
        let buf = c.buffer();
        ensure!(!buf.is_empty(), "NNTP disconnected");
        let n = buf.iter().position(|&b| b == b'\n').map_or(buf.len(), |i| i + 1);
        ensure!(v.len() + n <= 16384, "NNTP line too long");
        v.extend_from_slice(&buf[..n]);
        c.consume(n);
        if v.ends_with(b"\n") {
            ensure!(v.ends_with(b"\r\n"), "malformed NNTP line");
            return Ok(());
        }
    }
}
async fn status(c: &mut Conn) -> Result<u16> {
    let mut l = Vec::new();
    line(c, &mut l).await?;
    let status = l.get(..3).context("invalid NNTP response")?;
    Ok(std::str::from_utf8(status)?.parse()?)
}
async fn command(c: &mut Conn, cmd: &str) -> Result<u16> {
    c.write_all(format!("{cmd}\r\n").as_bytes()).await?;
    status(c).await
}
impl Pool {
    async fn connect(&self) -> Result<Conn> {
        let p = &self.p;
        let socket = self.socket().await?;
        let mut c = BufReader::new(socket);
        ensure!(matches!(status(&mut c).await?, 200 | 201), "NNTP greeting rejected");
        if let Some(user) = &p.user {
            match command(&mut c, &format!("AUTHINFO USER {user}")).await? {
                281 => (),
                381 => ensure!(
                    command(&mut c, &format!("AUTHINFO PASS {}", p.password.as_deref().unwrap_or_default())).await? == 281,
                    "NNTP authentication failed"
                ),
                _ => bail!("NNTP authentication failed"),
            }
        }
        Ok(c)
    }
    fn rank(&self) -> (bool, u64) {
        let stats = self.stats.lock().unwrap();
        let limit = self.p.max_connections.unwrap_or(4);
        let active = limit - self.slots.available_permits();
        let load = 1.0 + active as f64 / limit as f64;
        let penalty = 1.0 + stats.failures as f64 / (1 + stats.successes + stats.failures) as f64;
        (
            stats.retry_at.is_some_and(|t| t > Instant::now()),
            (stats.ewma_ms.unwrap_or(if active == 0 { 0. } else { 100. }) * load * penalty * 1000.) as u64,
        )
    }
    async fn socket(&self) -> Result<Box<dyn Socket>> {
        let p = &self.p;
        #[cfg(test)]
        if let Some(mock) = &self.mock {
            let (client, server) = tokio::io::duplex(8192);
            mock.send(server)?;
            return Ok(Box::new(client) as Box<dyn Socket>);
        }
        let tcp = TcpStream::connect((p.host.as_str(), p.port)).await?;
        let socket: Box<dyn Socket> = if p.require_tls == Some(true) || matches!(p.port, 563 | 443) {
            Box::new(TlsConnector::from(TLS.clone()).connect(ServerName::try_from(p.host.clone())?, tcp).await?)
        } else {
            Box::new(tcp)
        };
        Ok(socket)
    }
    async fn checkout(&self) -> Result<Conn> {
        loop {
            let idle = self.idle.lock().unwrap().pop();
            let Some(mut c) = idle else { return self.connect().await };
            if c.fill_buf().now_or_never().is_none() {
                return Ok(c);
            }
        }
    }
    fn hedge_delay(&self) -> Duration {
        let ms = self.stats.lock().unwrap().ewma_ms.map_or(250., |ms| (1.5 * ms).clamp(150., 8000.));
        Duration::from_secs_f64(ms / 1000.)
    }
    async fn attempt(
        &self,
        index: usize,
        id: &str,
        _permit: tokio::sync::SemaphorePermit<'_>,
        sent: oneshot::Sender<Instant>,
    ) -> (usize, Result<Article>) {
        let mut start = Instant::now();
        let result = async {
            let mut c = timeout(LIMIT, self.checkout()).await.context("NNTP connection setup timed out")??;
            start = Instant::now();
            let article = timeout(BODY_LIMIT, Self::body(&mut c, id, sent)).await.context("NNTP BODY timed out")??;
            // Cancellation, malformed replies and decode failures drop the socket.
            self.idle.lock().unwrap().push(c);
            Ok(article)
        }
        .await;
        self.stats.lock().unwrap().record(start.elapsed(), &result);
        (index, result)
    }
    async fn body(c: &mut Conn, id: &str, sent: oneshot::Sender<Instant>) -> Result<Article> {
        c.write_all(format!("BODY <{id}>\r\n").as_bytes()).await?;
        let _ = sent.send(Instant::now());
        let code = status(c).await?;
        if code == 430 {
            return Err(Missing.into());
        }
        ensure!(code == 222, "NNTP BODY failed ({code})");
        let mut body = Vec::new();
        let mut row = Vec::new();
        loop {
            line(c, &mut row).await?;
            if row == b".\r\n" {
                return yenc::decode(&body);
            }
            body.extend_from_slice(row.strip_prefix(b".").unwrap_or(&row));
            ensure!(body.len() <= 32 * 1024 * 1024, "NNTP article too large");
        }
    }
}
impl Client {
    #[cfg(test)]
    pub fn mock(servers: Vec<(String, Mock)>) -> Self {
        let config = servers.iter().map(|(s, _)| s.as_str()).collect::<String>();
        let mut client = Self::new(&config).unwrap();
        for (pool, (_, server)) in Arc::get_mut(&mut client.pools).unwrap().iter_mut().zip(servers) {
            pool.mock = Some(server);
        }
        client
    }
    pub fn new(s: &str) -> Result<Self> {
        let cfg: ProviderFile = toml::from_str(s).map_err(|_| anyhow::anyhow!("invalid providers.toml"))?;
        ensure!(!cfg.providers.is_empty(), "no providers");
        let mut pools = vec![];
        for p in cfg.providers {
            let n = p.max_connections.unwrap_or(4);
            ensure!(
                (1..=Semaphore::MAX_PERMITS).contains(&n) && p.user.iter().chain(&p.password).all(|s| !s.contains(['\r', '\n'])),
                "invalid provider settings"
            );
            let backup = p.backup.unwrap_or(false);
            pools.push(Pool {
                #[cfg(test)]
                mock: None,
                backup,
                p,
                slots: Semaphore::new(n),
                idle: Mutex::default(),
                stats: Mutex::default(),
            });
        }
        let ms = std::env::var("USENET_HEDGE_MS").ok().and_then(|s| s.parse::<u64>().ok());
        Ok(Self { hedge: ms.map(|ms| Duration::from_millis(ms.min(8000))), flights: Mutex::default(), pools: Arc::new(pools) })
    }
    pub async fn article(&self, id: &str) -> Result<(Article, &str)> {
        let id = id.trim().trim_start_matches('<').trim_end_matches('>');
        ensure!(!id.is_empty() && !id.contains(['<', '>']) && id.bytes().all(|b| b.is_ascii_graphic()), "invalid message-id");
        let flight = {
            let mut flights = self.flights.lock().unwrap();
            // The last waiter owns cancellation. Dropping the first waiter alone
            // must not restart BODY for the others.
            flights.retain(|_, f| f.upgrade().is_some());
            if let Some(flight) = flights.get(id).and_then(Flight::upgrade) {
                flight
            } else {
                let pools = self.pools.clone();
                let hedge = self.hedge;
                // Start with the configured order; measured rank takes over quickly.
                let start = 0;
                let key = id.to_owned();
                let flight = async move {
                    Self::race(&pools, &key, hedge, start)
                        .await
                        .map_err(|e| ArticleError { missing: e.is::<Missing>(), detail: format!("{e:#}") })
                }
                .boxed()
                .shared();
                flights.insert(id.to_owned(), flight.downgrade().unwrap());
                flight
            }
        };
        let (article, index) = flight.await?;
        Ok((article, &self.pools[index].p.name))
    }
    async fn race(pools: &[Pool], id: &str, hedge: Option<Duration>, start: usize) -> Result<(Article, usize)> {
        let n = pools.len();
        let mut candidates = (0..n).cycle().skip(start).take(n).collect::<Vec<_>>();
        candidates.sort_by_cached_key(|&i| pools[i].rank());
        // Backup providers and cooling primary providers are only a last resort.
        let (mut primaries, backups): (Vec<usize>, Vec<usize>) = candidates.iter().partition(|&&i| !pools[i].backup);
        if primaries.is_empty() {
            primaries = backups.clone();
        }
        let healthy = primaries.iter().take_while(|&&i| !pools[i].rank().0).count();
        let mut candidates = primaries[..healthy.max(1)].to_vec();
        let mut reserve = primaries[healthy.max(1)..].to_vec();
        reserve.extend(backups.into_iter().filter(|i| !candidates.contains(i)));
        let mut running = FuturesUnordered::new();
        let mut pending: Option<(oneshot::Receiver<Instant>, Duration)> = None;
        loop {
            let acquire = async {
                if let Some((sent, delay)) = &mut pending {
                    if let Ok(start) = sent.await {
                        sleep_until(start + *delay).await;
                    }
                }
                let permits = candidates.iter().map(|&i| Box::pin(async move { (i, pools[i].slots.acquire().await) }));
                futures::future::select_all(permits).await.0
            };
            tokio::select! {
                biased;
                Some((i, result)) = running.next(), if !running.is_empty() => match result {
                    Ok(article) => return Ok((article, i)),
                    Err(e) => {
                        if running.is_empty() && candidates.is_empty() {
                            if reserve.is_empty() {
                                return Err(e).context("all NNTP providers failed");
                            }
                            candidates.append(&mut reserve);
                        }
                        pending = None;
                    }
                },
                (i, permit) = acquire, if !candidates.is_empty() => {
                    candidates.retain(|&j| j != i);
                    let (tx, rx) = oneshot::channel();
                    running.push(pools[i].attempt(i, id, permit?, tx));
                    pending = Some((rx, hedge.unwrap_or_else(|| pools[i].hedge_delay())));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{article, server};
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn missing_does_not_change_rank_or_circuit() {
        let client = Client::mock(vec![slow().0]);
        let pool = &client.pools[0];
        pool.stats.lock().unwrap().ewma_ms = Some(100.);
        for failures in 0..=3 {
            let before = pool.rank();
            for _ in 0..500 {
                pool.stats.lock().unwrap().record(Duration::from_secs(2), &Err(Missing.into()));
            }
            assert_eq!(pool.rank(), before);
            let mut stats = pool.stats.lock().unwrap();
            assert_eq!(stats.consecutive, failures);
            assert_eq!(stats.failures, failures as u64);
            stats.record(Duration::from_millis(100), &Err(anyhow::anyhow!("timeout")));
        }
    }

    fn slow() -> ((String, Mock), tokio::sync::mpsc::UnboundedReceiver<tokio::io::DuplexStream>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        (("[[providers]]\nname='slow'\nhost='local'\nport=119\nmax_connections=1\n".into(), tx), rx)
    }

    #[tokio::test(start_paused = true)]
    async fn greeting_does_not_trigger_hedge_or_inflate_ewma() {
        let (first, mut sockets) = slow();
        let (other, second) = slow();
        let mut client = Client::mock(vec![first, other]);
        client.hedge = None;
        let pool = &client.pools[0];
        assert_eq!(pool.hedge_delay(), Duration::from_millis(250));
        let (result, ()) = tokio::join!(client.article("id"), async {
            let mut socket = BufReader::new(sockets.recv().await.unwrap());
            tokio::time::sleep(Duration::from_secs(2)).await;
            assert!(second.is_empty());
            socket.write_all(b"200 hi\r\n").await.unwrap();
            socket.read_line(&mut String::new()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
            socket.write_all(b"222 body\r\n").await.unwrap();
            socket.write_all(&article(b"x", 0, 1)).await.unwrap();
            socket.write_all(b".\r\n").await.unwrap();
        });
        assert!(result.is_ok());
        assert!(second.is_empty());
        assert!((300..310).contains(&pool.hedge_delay().as_millis()));
    }

    #[tokio::test(start_paused = true)]
    async fn timeouts_count_once_and_discard_socket() {
        for (limit, message) in [(LIMIT, "setup timed out"), (BODY_IDLE, "idle timeout"), (BODY_LIMIT, "BODY timed out")] {
            let (provider, mut sockets) = slow();
            let client = Client::mock(vec![provider]);
            let start = Instant::now();
            let server = async {
                let mut socket = BufReader::new(sockets.recv().await.unwrap());
                if limit != LIMIT {
                    socket.write_all(b"200 hi\r\n").await.unwrap();
                    socket.read_line(&mut String::new()).await.unwrap();
                    socket.write_all(b"222 body\r\npartial").await.unwrap();
                    if limit == BODY_LIMIT {
                        for _ in 0..5 {
                            tokio::time::sleep(Duration::from_secs(10)).await;
                            socket.write_all(b"x").await.unwrap();
                        }
                    }
                }
                assert_eq!(socket.read_line(&mut String::new()).await.unwrap(), 0);
            };
            let (result, ()) = tokio::join!(client.article("id"), server);
            assert!(result.err().unwrap().to_string().contains(message));
            assert!((limit..limit + Duration::from_millis(10)).contains(&start.elapsed()));
            let pool = &client.pools[0];
            assert!(pool.idle.lock().unwrap().is_empty());
            let stats = pool.stats.lock().unwrap();
            assert_eq!((stats.failures, stats.successes, stats.consecutive), (1, 0, 1));
        }
    }

    #[tokio::test]
    async fn hedge_closes_partial_body_and_releases_slot() {
        let (slow, mut sockets) = slow();
        let fast = server("fast", HashMap::from([("id".into(), article(b"abc", 0, 3))]), false);
        let mut client = Client::mock(vec![slow, fast]);
        client.hedge = Some(Duration::from_millis(30));
        timeout(Duration::from_secs(2), async {
            let stalled = async {
                let mut socket = BufReader::new(sockets.recv().await.unwrap());
                socket.write_all(b"200 hi\r\n").await.unwrap();
                let mut cmd = String::new();
                socket.read_line(&mut cmd).await.unwrap();
                assert_eq!(cmd, "BODY <id>\r\n");
                socket.write_all(b"222 body\r\npartial").await.unwrap();
                assert_eq!(socket.read_line(&mut cmd).await.unwrap(), 0);
            };
            let start = Instant::now();
            let (a, b, ()) = tokio::join!(client.article("id"), client.article("<id>"), stalled);
            assert!(start.elapsed() >= client.hedge.unwrap());
            for result in [a, b] {
                let (data, provider) = result.unwrap();
                assert_eq!(provider, "fast");
                assert_eq!(&data.data[..], b"abc");
            }
            assert_eq!(client.pools[1].stats.lock().unwrap().successes, 1);
            let pool = &client.pools[0];
            assert_eq!(pool.slots.available_permits(), 1);
            assert!(pool.idle.lock().unwrap().is_empty());
            assert!(sockets.is_empty());
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn circuit_skips_failed_provider_until_cooldown_expires() {
        let (bad, mut sockets) = slow();
        let good = server("good", HashMap::from([("ok".into(), article(b"x", 0, 1))]), false);
        let mut client = Client::mock(vec![bad, good]);
        client.hedge = Some(Duration::from_secs(1));
        for _ in 0..3 {
            let (result, ()) = tokio::join!(client.article("missing"), async {
                let mut socket = sockets.recv().await.unwrap();
                socket.write_all(b"400 unavailable\r\n").await.unwrap();
            });
            assert!(result.is_err());
        }
        let bad = &client.pools[0];
        assert!(bad.rank().0);
        assert!(!client.pools[1].rank().0);
        // Even when the healthy pool is busy the open circuit must stay quiet.
        let permit = client.pools[1].slots.acquire().await.unwrap();
        let mut request = std::pin::pin!(client.article("ok"));
        assert!(futures::poll!(&mut request).is_pending());
        assert!(sockets.is_empty());
        drop(permit);
        assert_eq!(request.await.unwrap().1, "good");
        bad.stats.lock().unwrap().retry_at = Some(Instant::now());
        assert!(!bad.rank().0);
    }
}
