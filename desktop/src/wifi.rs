use mdns_sd::{ServiceDaemon, ServiceInfo};
use pocketperiph_secure::{
    accept_pair, accept_reconnect, key_id, preface, Identity, Key, Mode, PairingCode, SecureStream,
};
use std::{
    env, fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tempfile::NamedTempFile;

fn config() -> io::Result<PathBuf> {
    let (var, suffix) = if cfg!(windows) {
        ("APPDATA", "PocketPeriph")
    } else if cfg!(target_os = "macos") {
        ("HOME", "Library/Application Support/PocketPeriph")
    } else if env::var_os("XDG_CONFIG_HOME").is_some() {
        ("XDG_CONFIG_HOME", "pocketperiph")
    } else {
        ("HOME", ".config/pocketperiph")
    };
    Ok(
        PathBuf::from(
            env::var_os(var).ok_or_else(|| io::Error::other("missing config directory"))?,
        )
        .join(suffix),
    )
}
fn save(dir: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    let mut file = NamedTempFile::new_in(dir)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    file.persist(dir.join(name))?;
    Ok(())
}
fn limits(socket: &TcpStream, time: Duration) -> io::Result<()> {
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(time))?;
    socket.set_write_timeout(Some(time))?;
    socket.set_nodelay(true)
}
fn line(reader: &mut impl BufRead) -> io::Result<String> {
    let mut text = String::new();
    reader.take(8192).read_line(&mut text)?;
    if !text.ends_with('\n') {
        return Err(io::Error::other("incomplete control message"));
    }
    text.pop();
    Ok(text)
}

struct Invitation {
    generation: u64,
    code: Option<PairingCode>,
    waiter: TcpStream,
    expires: Instant,
}
struct State {
    dir: PathBuf,
    phones: Vec<(Key, String)>,
    invite: Option<Invitation>,
    generation: u64,
}
impl State {
    fn update(&mut self, phones: Vec<(Key, String)>) -> io::Result<()> {
        save(&self.dir, "paired.json", &serde_json::to_vec(&phones)?)?;
        self.phones = phones;
        Ok(())
    }
}
pub(crate) type Incoming = (SecureStream<TcpStream>, Peer);
pub(crate) struct Peer {
    state: Arc<Mutex<State>>,
    key: Key,
    invite: Option<u64>,
}
impl Peer {
    pub fn hello(&self, name: &str) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        if let Some(generation) = self.invite {
            if !state
                .invite
                .as_ref()
                .is_some_and(|slot| slot.generation == generation && Instant::now() < slot.expires)
            {
                return Err(io::Error::other("invitation expired"));
            }
            let mut phones = state.phones.clone();
            phones.retain(|(key, _)| key != &self.key);
            phones.push((self.key, name.into()));
            state.update(phones)?;
            if let Some(mut slot) = state.invite.take() {
                let _ = writeln!(slot.waiter, "{}", serde_json::to_string(name)?);
            }
            log::info!("paired phone name={name}");
        } else if !state.phones.iter().any(|(key, _)| key == &self.key) {
            return Err(io::Error::other("unknown phone"));
        }
        log::info!("wifi phone connected name={name}");
        Ok(())
    }
}
fn handshake(
    mut socket: TcpStream,
    id: &Identity,
    state: Arc<Mutex<State>>,
) -> io::Result<Incoming> {
    let (stream, key, invite) = match preface(&mut socket)? {
        Mode::Reconnect => {
            let (stream, key) = accept_reconnect(socket, id, |peer| {
                state
                    .lock()
                    .unwrap()
                    .phones
                    .iter()
                    .any(|(key, _)| key == peer)
            })?;
            (stream, key, None)
        }
        Mode::Pair => {
            let (generation, mut code) = {
                let mut lock = state.lock().unwrap();
                let slot = lock
                    .invite
                    .as_mut()
                    .ok_or_else(|| io::Error::other("no invitation"))?;
                (
                    slot.generation,
                    slot.code
                        .take()
                        .ok_or_else(|| io::Error::other("invitation unavailable"))?,
                )
            };
            let result = accept_pair(socket, id, &mut code);
            if result.is_err() {
                if let Some(slot) = state
                    .lock()
                    .unwrap()
                    .invite
                    .as_mut()
                    .filter(|slot| slot.generation == generation)
                {
                    slot.code = Some(code);
                }
            }
            let (stream, key) = result?;
            (stream, key, Some(generation))
        }
    };
    Ok((stream, Peer { key, state, invite }))
}

pub struct Wifi {
    pub(crate) incoming: mpsc::Receiver<Incoming>,
    stop: mpsc::Sender<()>,
    listener_thread: Option<thread::JoinHandle<()>>,
    mdns: ServiceDaemon,
    _lock: fs::File,
    port: u16,
}
impl Drop for Wifi {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.listener_thread.take() {
            let _ = worker.join();
        }
        let _ = self.mdns.shutdown();
    }
}

#[derive(Default)]
struct Workers(Vec<(Instant, TcpStream, thread::JoinHandle<()>)>);
impl Workers {
    fn poll(
        &mut self,
        listener: &TcpListener,
        capacity: usize,
        handle: impl FnOnce(TcpStream) + Send + 'static,
    ) {
        self.0.retain(|(start, socket, worker)| {
            if worker.is_finished() {
                return false;
            }
            if start.elapsed() >= Duration::from_secs(5) {
                let _ = socket.shutdown(Shutdown::Both);
            }
            true
        });
        if self.0.len() >= capacity {
            return;
        }
        if let Ok((socket, _)) = listener.accept() {
            if let Ok(copy) = socket.try_clone() {
                self.0
                    .push((Instant::now(), copy, thread::spawn(move || handle(socket))));
            }
        }
    }
}
impl Drop for Workers {
    fn drop(&mut self) {
        for (_, socket, worker) in self.0.drain(..) {
            let _ = socket.shutdown(Shutdown::Both);
            let _ = worker.join();
        }
    }
}
impl Wifi {
    pub fn bind(port: u16, name: &str) -> io::Result<Self> {
        Self::bind_in(port, name, config()?)
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn bind_in(port: u16, name: &str, dir: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("daemon.lock"))?;
        lock.try_lock()?;
        let path = dir.join("identity.key");
        let id = Arc::new(match Identity::load(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let id = Identity::generate()?;
                id.save(&path)?;
                id
            }
            result => result?,
        });
        let phones = match fs::read(dir.join("paired.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let desktop = id.desktop_id();
        let mdns = ServiceDaemon::new().map_err(io::Error::other)?;
        let info = ServiceInfo::new(
            "_pocketperiph._tcp.local.",
            &desktop,
            &format!("pp-{desktop}.local."),
            "",
            port,
            &[("v", "1"), ("id", desktop.as_str()), ("name", name)][..],
        )
        .map_err(io::Error::other)?
        .enable_addr_auto();
        mdns.register(info).map_err(io::Error::other)?;
        log::info!("wifi listening on 0.0.0.0:{port}");
        log::info!("mdns advertised id={desktop}");
        let control = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        control.set_nonblocking(true)?;
        let token = Identity::generate()?.public_key();
        save(
            &dir,
            "control.json",
            &serde_json::to_vec(&(control.local_addr()?.port(), token))?,
        )?;
        let state = Arc::new(Mutex::new(State {
            dir,
            phones,
            invite: None,
            generation: 0,
        }));
        let (sender, incoming) = mpsc::sync_channel(8);
        let (stop, done) = mpsc::channel();
        let listener_thread = thread::spawn(move || {
            let mut handshakes = Workers::default();
            let mut commands = Workers::default();
            while matches!(done.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                {
                    let state = state.clone();
                    let id = id.clone();
                    let sender = sender.clone();
                    handshakes.poll(&listener, 8, move |socket| {
                        match limits(&socket, Duration::from_secs(5))
                            .and_then(|_| handshake(socket, &id, state))
                        {
                            Ok(session) => {
                                let _ = sender.try_send(session);
                            }
                            Err(error) => log::info!("wifi auth failed reason={error}"),
                        }
                    });
                }
                {
                    let state = state.clone();
                    commands.poll(&control, 2, move |mut socket| {
                        let _ = serve_control(&mut socket, &token, &state);
                    });
                }
                {
                    let mut state = state.lock().unwrap();
                    if state
                        .invite
                        .as_ref()
                        .is_some_and(|invite| Instant::now() >= invite.expires)
                    {
                        state.invite = None;
                    }
                }
                thread::sleep(Duration::from_millis(10));
            }
        });
        Ok(Self {
            incoming,
            stop,
            listener_thread: Some(listener_thread),
            mdns,
            _lock: lock,
            port,
        })
    }
}
fn serve_control(socket: &mut TcpStream, expected: &Key, state: &Mutex<State>) -> io::Result<()> {
    limits(socket, Duration::from_secs(1))?;
    let request = line(&mut BufReader::new(&mut *socket))?;
    let (token, command, arg): (Key, String, String) = serde_json::from_str(&request)?;
    if !bool::from(expected.ct_eq(&token)) {
        return Err(io::Error::other("invalid control token"));
    }
    let mut state = state.lock().unwrap();
    match command.as_str() {
        "pair" => {
            let code = PairingCode::generate()?;
            writeln!(socket, "{}", code.digits())?;
            state.generation += 1;
            state.invite = Some(Invitation {
                generation: state.generation,
                code: Some(code),
                waiter: socket.try_clone()?,
                expires: Instant::now() + Duration::from_secs(120),
            });
            log::info!("pairing code issued (expires in 120 s)");
        }
        "paired" => {
            let list: Vec<_> = state
                .phones
                .iter()
                .map(|(key, name)| (key_id(key), name))
                .collect();
            writeln!(socket, "{}", serde_json::to_string(&list)?)?;
        }
        "unpair" => {
            let mut phones = state.phones.clone();
            let matches: Vec<_> = phones
                .iter()
                .enumerate()
                .filter(|(_, (key, name))| key_id(key) == arg || name == &arg)
                .map(|(index, _)| index)
                .collect();
            if let [index] = matches.as_slice() {
                phones.remove(*index);
                state.update(phones)?;
                writeln!(socket, "ok")?;
            } else {
                writeln!(socket, "unrecognized or ambiguous phone; use its id")?;
            }
        }
        _ => return Err(io::Error::other("invalid control command")),
    }
    Ok(())
}
pub fn command(cmd: &str, arg: &str) -> io::Result<()> {
    let (port, token): (u16, Key) =
        serde_json::from_slice(&fs::read(config()?.join("control.json"))?)?;
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    limits(&socket, Duration::from_secs(120))?;
    writeln!(socket, "{}", serde_json::to_string(&(token, cmd, arg))?)?;
    let mut reader = BufReader::new(socket);
    let reply = line(&mut reader)?;
    match cmd {
        "pair" => {
            println!("{reply}");
            io::stdout().flush()?;
            let name: String = serde_json::from_str(&line(&mut reader)?)?;
            println!("paired phone name={name}");
        }
        "paired" => {
            let phones: Vec<(String, String)> = serde_json::from_str(&reply)?;
            for (id, name) in phones {
                println!("{id}\t{name}");
            }
        }
        _ if reply != "ok" => return Err(io::Error::other(reply)),
        _ => println!("{reply}"),
    };
    Ok(())
}
