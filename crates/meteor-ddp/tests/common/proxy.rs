//! A proxy for tests: CONNECT, requests with a whole address, SOCKS5 (told apart by the first
//! byte). It alone knows the names it is given, so a connection to one proves that nobody looked
//! it up here. Also a module of the tests of `rocketchat` (`#[path]`): only `tokio`,
//! `tokio-rustls` and `base64`.
#![allow(clippy::unwrap_used)]
#![allow(dead_code)]

use std::io;
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;

/// How the proxy behaves from the next connection on.
#[derive(Clone)]
pub enum Manner {
    /// Everybody may pass, with or without a sign-in.
    Pass,
    /// Only with this user name and password (Basic, RFC 1929).
    SignIn(&'static str, &'static str),
    /// Wants a Windows sign-in; over SOCKS5 no method is acceptable.
    OnlyNtlm,
    /// Opens no tunnel (403), and passes requests with a whole address on; over SOCKS5 as
    /// [`Pass`](Self::Pass).
    NoTunnel,
    /// Refuses with this HTTP status; over SOCKS5 with the reply 2 (not allowed).
    Status(u16),
    /// These bytes answer the first request, whatever it is.
    Answer(Vec<u8>),
    /// Reads and never answers.
    Silent,
    /// The head of its answer has 5 MB.
    LongHead,
    /// Closes, or resets, the connection in place of an answer.
    Closes,
    Resets,
    /// Opens the connection and speaks before the client does (CONNECT only).
    Early,
}

pub struct TestProxy {
    pub port: u16,
    shared: Arc<Shared>,
}

struct Shared {
    names: Vec<(String, u16)>,
    manner: Mutex<Manner>,
    heads: Mutex<Vec<String>>,
    signed: Mutex<Vec<(String, String)>>,
    cut: watch::Sender<()>,
}

impl TestProxy {
    /// `names`: which port of this machine an invented name leads to.
    pub async fn start(names: &[(&str, u16)], manner: Manner) -> Self {
        Self::serve(names, manner, None).await
    }

    /// The same as an `https://` proxy.
    pub async fn start_tls(names: &[(&str, u16)], manner: Manner, tls: Arc<ServerConfig>) -> Self {
        Self::serve(names, manner, Some(TlsAcceptor::from(tls))).await
    }

    async fn serve(names: &[(&str, u16)], manner: Manner, tls: Option<TlsAcceptor>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Shared {
            names: names.iter().map(|(n, p)| ((*n).into(), *p)).collect(),
            manner: Mutex::new(manner),
            heads: Mutex::default(),
            signed: Mutex::default(),
            cut: watch::channel(()).0,
        });
        let of_tasks = Arc::clone(&shared);
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (shared, tls) = (Arc::clone(&of_tasks), tls.clone());
                tokio::spawn(async move {
                    let mut cut = shared.cut.subscribe();
                    if matches!(*shared.manner.lock().unwrap(), Manner::Resets) {
                        tcp.set_zero_linger()?;
                    }
                    let served = async {
                        match tls {
                            None => shared.client(tcp).await,
                            Some(tls) => shared.client(tls.accept(tcp).await?).await,
                        }
                    };
                    tokio::select! {
                        result = served => result,
                        _ = cut.changed() => Ok(()),
                    }
                });
            }
        });
        Self { port, shared }
    }

    pub fn set(&self, manner: Manner) {
        *self.shared.manner.lock().unwrap() = manner;
    }

    /// The head of every HTTP request so far; of SOCKS5 a line `SOCKS5 host:port`.
    pub fn heads(&self) -> Vec<String> {
        self.shared.heads.lock().unwrap().clone()
    }

    /// Every user name and password so far, as the proxy understood them.
    pub fn signed(&self) -> Vec<(String, String)> {
        self.shared.signed.lock().unwrap().clone()
    }

    /// Drops every open connection.
    pub fn cut(&self) {
        self.shared.cut.send_replace(());
    }
}

impl Shared {
    async fn client<S: AsyncRead + AsyncWrite + Unpin>(&self, mut s: S) -> io::Result<()> {
        let manner = self.manner.lock().unwrap().clone();
        let first = s.read_u8().await?;
        let socks = first == 5;
        let head = if socks {
            let mut methods = vec![0; usize::from(s.read_u8().await?)];
            s.read_exact(&mut methods).await?;
            if let Manner::Pass | Manner::NoTunnel | Manner::SignIn(..) | Manner::Status(_) = manner
            {
                return self.socks(s, methods[0], &manner).await;
            }
            String::new()
        } else {
            let mut head = vec![first];
            while !head.ends_with(b"\r\n\r\n") {
                head.push(s.read_u8().await?);
            }
            String::from_utf8(head).unwrap()
        };
        self.heads.lock().unwrap().push(head.clone());
        let sign_in = head
            .lines()
            .find_map(|l| l.strip_prefix("Proxy-Authorization: Basic "))
            .or_else(|| {
                head.lines()
                    .find_map(|l| l.strip_prefix("proxy-authorization: Basic "))
            })
            .map(|b| {
                let text = String::from_utf8(STANDARD.decode(b).unwrap()).unwrap();
                let (user, password) = text.split_once(':').unwrap();
                (user.to_owned(), password.to_owned())
            });
        self.signed.lock().unwrap().extend(sign_in.clone());
        let ask = |methods: &str| format!("HTTP/1.1 407 Who\r\n{methods}Content-Length: 0\r\n\r\n");
        let refusal = match manner {
            Manner::Pass => None,
            Manner::NoTunnel => head
                .starts_with("CONNECT ")
                .then(|| "HTTP/1.1 403 No\r\n\r\n".into()),
            Manner::SignIn(user, password) => (sign_in != Some((user.into(), password.into())))
                .then(|| ask("Proxy-Authenticate: Basic realm=\"a, b\"\r\n")),
            Manner::OnlyNtlm if socks => {
                s.write_all(&[5, 0xff]).await?;
                return s.shutdown().await;
            }
            Manner::OnlyNtlm => Some(ask(
                "Proxy-Authenticate: Negotiate\r\nProxy-Authenticate: NTLM\r\n",
            )),
            Manner::Status(status) => Some(format!("HTTP/1.1 {status} No\r\n\r\n")),
            Manner::Answer(bytes) => {
                s.write_all(&bytes).await?;
                return s.shutdown().await;
            }
            Manner::Silent => {
                // Ends when the client leaves.
                return tokio::io::copy(&mut s, &mut tokio::io::sink())
                    .await
                    .map(drop);
            }
            Manner::LongHead => {
                s.write_all(b"HTTP/1.1 200 OK\r\nX: ").await?;
                return s.write_all(&vec![b'x'; 5 << 20]).await;
            }
            Manner::Closes | Manner::Resets => return Ok(()),
            Manner::Early => Some("HTTP/1.1 200 OK\r\n\r\nhello".into()),
        };
        if let Some(refusal) = refusal {
            s.write_all(refusal.as_bytes()).await?;
            return s.shutdown().await;
        }
        let (line, headers) = head.split_once("\r\n").unwrap();
        let mut words = line.split(' ');
        let (method, address) = (words.next().unwrap(), words.next().unwrap());
        if method == "CONNECT" {
            let Some(mut server) = self.reach(address).await else {
                return s.write_all(b"HTTP/1.1 502 No\r\n\r\n").await;
            };
            s.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .await?;
            return copy_bidirectional(&mut s, &mut server).await.map(drop);
        }
        let address = address.strip_prefix("http://").unwrap();
        let (server, path) = address.split_once('/').unwrap_or((address, ""));
        let Some(mut server) = self.reach(server).await else {
            return s
                .write_all(b"HTTP/1.1 502 No\r\nContent-Length: 0\r\n\r\n")
                .await;
        };
        // One request a connection: the next one shows its head here again.
        let mut request = format!("{method} /{path} HTTP/1.1\r\nConnection: close\r\n");
        for header in headers.lines().filter(|l| !l.is_empty()) {
            let name = header.split(':').next().unwrap().to_ascii_lowercase();
            if !matches!(&*name, "proxy-authorization" | "connection") {
                request.push_str(header);
                request.push_str("\r\n");
            }
        }
        request.push_str("\r\n");
        server.write_all(request.as_bytes()).await?;
        copy_bidirectional(&mut s, &mut server).await.map(drop)
    }

    async fn socks<S>(&self, mut s: S, method: u8, manner: &Manner) -> io::Result<()>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        if method == 0 && matches!(manner, Manner::SignIn(..)) {
            s.write_all(&[5, 0xff]).await?;
            return s.shutdown().await;
        }
        s.write_all(&[5, method]).await?;
        if method == 2 {
            assert_eq!(s.read_u8().await?, 1);
            let sign_in = (text(&mut s).await?, text(&mut s).await?);
            self.signed.lock().unwrap().push(sign_in.clone());
            let right = match manner {
                Manner::SignIn(user, password) => sign_in == ((*user).into(), (*password).into()),
                _ => true,
            };
            s.write_all(&[1, u8::from(!right)]).await?;
            if !right {
                return s.shutdown().await;
            }
        }
        let mut request = [0; 4];
        s.read_exact(&mut request).await?;
        assert_eq!(request[..3], [5, 1, 0]);
        let host = match request[3] {
            1 => std::net::Ipv4Addr::from(s.read_u32().await?).to_string(),
            3 => text(&mut s).await?,
            4 => format!("[{}]", std::net::Ipv6Addr::from(s.read_u128().await?)),
            other => panic!("address type {other}"),
        };
        let address = format!("{host}:{}", s.read_u16().await?);
        self.heads.lock().unwrap().push(format!("SOCKS5 {address}"));
        let server = match manner {
            Manner::Status(_) => Err(2),
            _ => self.reach(&address).await.ok_or(4),
        };
        // The address it says it uses is a name: the longest kind to read.
        let code = server.as_ref().err().copied().unwrap_or(0);
        s.write_all(&[5, code, 0, 3, 3, b'p', b'.', b'x', 0, 80])
            .await?;
        match server {
            Ok(mut server) => copy_bidirectional(&mut s, &mut server).await.map(drop),
            Err(_) => s.shutdown().await,
        }
    }

    /// An invented name, or an address of this machine as it is.
    async fn reach(&self, address: &str) -> Option<TcpStream> {
        let (host, port) = match address.rsplit_once(':') {
            Some((host, port)) if !port.ends_with(']') => (host, port.parse().ok()?),
            _ => (address, 80),
        };
        let port = match self.names.iter().find(|(name, _)| name == host) {
            Some((_, port)) => *port,
            None if matches!(host, "127.0.0.1" | "localhost") => port,
            None => return None,
        };
        TcpStream::connect(("127.0.0.1", port)).await.ok()
    }
}

/// A text after its length in one byte.
async fn text<S: AsyncRead + Unpin>(s: &mut S) -> io::Result<String> {
    let mut bytes = vec![0; usize::from(s.read_u8().await?)];
    s.read_exact(&mut bytes).await?;
    Ok(String::from_utf8(bytes).unwrap())
}
