use std::io::{self, Cursor, Read, Write};
use std::{
    net::TcpStream,
    sync::{Arc, Mutex},
};
pub const MAX_PLAINTEXT: usize = 65535 - 16;
pub(crate) fn auth() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "authentication failed (wrong or expired code)",
    )
}
pub fn read_record(socket: &mut impl Read) -> io::Result<Vec<u8>> {
    read_sized(socket, None)
}
pub(crate) fn read_sized(socket: &mut impl Read, expected: Option<usize>) -> io::Result<Vec<u8>> {
    let mut prefix = [0; 2];
    socket.read_exact(&mut prefix)?;
    let size = usize::from(u16::from_be_bytes(prefix));
    if size == 0 || expected.is_some_and(|expected| expected != size) {
        return Err(auth());
    }
    let mut record = vec![0; size];
    socket.read_exact(&mut record)?;
    Ok(record)
}
pub fn write_record(socket: &mut impl Write, data: &[u8]) -> io::Result<()> {
    let size = u16::try_from(data.len()).map_err(|_| auth())?;
    if size == 0 {
        return Err(auth());
    }
    socket.write_all(&size.to_be_bytes())?;
    socket.write_all(data)?;
    socket.flush()
}
pub struct Cipher(pub(crate) snow::TransportState);
impl Cipher {
    pub fn encrypt(&mut self, data: &[u8]) -> io::Result<Vec<u8>> {
        if data.is_empty() || data.len() > MAX_PLAINTEXT {
            return Err(auth());
        }
        let mut out = vec![0; data.len() + 16];
        self.0.write_message(data, &mut out).map_err(|_| auth())?;
        Ok(out)
    }
    pub fn decrypt(&mut self, data: &[u8]) -> io::Result<Vec<u8>> {
        if !(17..=65535).contains(&data.len()) {
            return Err(auth());
        }
        let mut out = vec![0; data.len() - 16];
        self.0.read_message(data, &mut out).map_err(|_| auth())?;
        Ok(out)
    }
}
pub struct SecureStream<T> {
    socket: T,
    cipher: Cipher,
    plain: Cursor<Vec<u8>>,
    wire: Vec<u8>,
    outgoing: Vec<u8>,
}
impl<T> SecureStream<T> {
    pub(crate) fn new(socket: T, cipher: Cipher) -> Self {
        Self::with_pending(socket, cipher, &[])
    }
    pub(crate) fn with_pending(socket: T, cipher: Cipher, pending: &[u8]) -> Self {
        Self {
            socket,
            cipher,
            plain: Cursor::new(pending.to_vec()),
            wire: Vec::new(),
            outgoing: Vec::new(),
        }
    }
    pub fn socket(&self) -> &T {
        &self.socket
    }
    pub fn into_parts(self) -> (T, Cipher) {
        (self.socket, self.cipher)
    }
}
pub struct SecureReader {
    socket: TcpStream,
    cipher: Arc<Mutex<Cipher>>,
    plain: Cursor<Vec<u8>>,
    wire: Vec<u8>,
}
pub struct SecureWriter {
    socket: TcpStream,
    cipher: Arc<Mutex<Cipher>>,
    outgoing: Vec<u8>,
}
impl SecureStream<TcpStream> {
    pub fn try_split(self) -> io::Result<(SecureReader, SecureWriter)> {
        let cipher = Arc::new(Mutex::new(self.cipher));
        Ok((
            SecureReader {
                socket: self.socket.try_clone()?,
                cipher: cipher.clone(),
                plain: self.plain,
                wire: self.wire,
            },
            SecureWriter {
                socket: self.socket,
                cipher,
                outgoing: self.outgoing,
            },
        ))
    }
}
impl<T: Read> Read for SecureStream<T> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        read_plain(
            &mut self.socket,
            &mut self.plain,
            &mut self.wire,
            out,
            |data| self.cipher.decrypt(data),
        )
    }
}
impl Read for SecureReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        read_plain(
            &mut self.socket,
            &mut self.plain,
            &mut self.wire,
            out,
            |data| self.cipher.lock().unwrap().decrypt(data),
        )
    }
}
fn read_plain(
    socket: &mut impl Read,
    plain: &mut Cursor<Vec<u8>>,
    wire: &mut Vec<u8>,
    out: &mut [u8],
    mut decrypt: impl FnMut(&[u8]) -> io::Result<Vec<u8>>,
) -> io::Result<usize> {
    if out.is_empty() {
        return Ok(0);
    }
    loop {
        let bytes = plain.read(out)?;
        if bytes != 0 {
            return Ok(bytes);
        }
        let needed = if wire.len() < 2 {
            2
        } else {
            2 + u16::from_be_bytes([wire[0], wire[1]]) as usize
        };
        if wire.len() == needed {
            *plain = Cursor::new(decrypt(&wire[2..])?);
            wire.clear();
            continue;
        }
        let mut buf = [0; 8192];
        let cap = buf.len().min(needed - wire.len());
        let count = socket.read(&mut buf[..cap])?;
        if count == 0 {
            return if wire.is_empty() {
                Ok(0)
            } else {
                Err(io::ErrorKind::UnexpectedEof.into())
            };
        }
        wire.extend_from_slice(&buf[..count]);
    }
}
impl<T: Write> Write for SecureStream<T> {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        write_plain(&mut self.socket, &mut self.outgoing, input, |data| {
            self.cipher.encrypt(data)
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        flush_plain(&mut self.socket, &self.outgoing)
    }
}
impl Write for SecureWriter {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        write_plain(&mut self.socket, &mut self.outgoing, input, |data| {
            self.cipher.lock().unwrap().encrypt(data)
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        flush_plain(&mut self.socket, &self.outgoing)
    }
}
fn write_plain(
    socket: &mut impl Write,
    outgoing: &mut Vec<u8>,
    input: &[u8],
    mut encrypt: impl FnMut(&[u8]) -> io::Result<Vec<u8>>,
) -> io::Result<usize> {
    if input.is_empty() {
        return Ok(0);
    }
    let size = input.len().min(MAX_PLAINTEXT - outgoing.len());
    outgoing.extend_from_slice(&input[..size]);
    let mut complete = 0;
    while let Some((_, length)) = pocketperiph_proto::Frame::decode(&outgoing[complete..])
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
    {
        complete += length;
    }
    if complete != 0 {
        write_record(socket, &encrypt(&outgoing[..complete])?)?;
        outgoing.drain(..complete);
    }
    Ok(size)
}
fn flush_plain(socket: &mut impl Write, outgoing: &[u8]) -> io::Result<()> {
    if outgoing.is_empty() {
        socket.flush()
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "incomplete PocketPeriph frame",
        ))
    }
}
