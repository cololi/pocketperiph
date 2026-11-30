use std::io::{self, Cursor, Read, Write};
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
impl<T: Read> Read for SecureStream<T> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            let bytes = self.plain.read(out)?;
            if bytes != 0 {
                return Ok(bytes);
            }
            let needed = if self.wire.len() < 2 {
                2
            } else {
                2 + u16::from_be_bytes([self.wire[0], self.wire[1]]) as usize
            };
            if self.wire.len() == needed {
                self.plain = Cursor::new(self.cipher.decrypt(&self.wire[2..])?);
                self.wire.clear();
                continue;
            }
            let mut buf = [0; 8192];
            let cap = buf.len().min(needed - self.wire.len());
            let count = self.socket.read(&mut buf[..cap])?;
            if count == 0 {
                return if self.wire.is_empty() {
                    Ok(0)
                } else {
                    Err(io::ErrorKind::UnexpectedEof.into())
                };
            }
            self.wire.extend_from_slice(&buf[..count]);
        }
    }
}
impl<T: Write> Write for SecureStream<T> {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        if input.is_empty() {
            return Ok(0);
        }
        let size = input.len().min(MAX_PLAINTEXT - self.outgoing.len());
        self.outgoing.extend_from_slice(&input[..size]);
        let mut complete = 0;
        while let Some((_, length)) = pocketperiph_proto::Frame::decode(&self.outgoing[complete..])
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
        {
            complete += length;
        }
        if complete != 0 {
            write_record(
                &mut self.socket,
                &self.cipher.encrypt(&self.outgoing[..complete])?,
            )?;
            self.outgoing.drain(..complete);
        }
        Ok(size)
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.outgoing.is_empty() {
            self.socket.flush()
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "incomplete PocketPeriph frame",
            ))
        }
    }
}
