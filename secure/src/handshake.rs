use crate::transport::{auth, read_record, read_sized, write_record, Cipher, SecureStream};
use curve25519_dalek::montgomery::MontgomeryPoint;
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use snow::{Builder, HandshakeState};
use spake2::{Ed25519Group, Identity as Party, Password, Spake2};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
    time::{Duration, Instant},
};

pub type Key = [u8; 32];
pub struct Identity(Key);
impl Identity {
    pub fn generate() -> io::Result<Self> {
        let mut secret = [0; 32];
        OsRng
            .try_fill_bytes(&mut secret)
            .map_err(io::Error::other)?;
        Ok(Self(secret))
    }
    pub fn from_secret(secret: Key) -> Self {
        Self(secret)
    }
    pub fn secret(&self) -> &Key {
        &self.0
    }
    pub fn public_key(&self) -> Key {
        MontgomeryPoint::mul_base_clamped(self.0).to_bytes()
    }
    pub fn desktop_id(&self) -> String {
        key_id(&self.public_key())
    }
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(path)?;
        file.write_all(&self.0)?;
        file.sync_all()
    }
    pub fn load(path: &Path) -> io::Result<Self> {
        let file = fs::File::open(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if file.metadata()?.permissions().mode() & 0o077 != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "identity must be private",
                ));
            }
        }
        let mut bytes = Vec::new();
        file.take(33).read_to_end(&mut bytes)?;
        Ok(Self(bytes.try_into().map_err(|_| auth())?))
    }
}
pub fn key_id(key: &Key) -> String {
    format!("{:x}", Sha256::digest(key))[..16].into()
}

pub struct PairingCode {
    digits: String,
    expiry: Instant,
    attempts: u8,
}
impl PairingCode {
    pub fn generate() -> io::Result<Self> {
        let value = loop {
            let mut buf = [0; 4];
            OsRng.try_fill_bytes(&mut buf).map_err(io::Error::other)?;
            let value = u32::from_ne_bytes(buf);
            if value < u32::MAX - u32::MAX % 1_000_000 {
                break value % 1_000_000;
            }
        };
        Ok(Self {
            digits: format!("{value:06}"),
            expiry: Instant::now() + Duration::from_secs(120),
            attempts: 5,
        })
    }
    pub fn digits(&self) -> &str {
        &self.digits
    }
    pub fn attempt(&mut self) -> io::Result<&str> {
        if self.attempts == 0 || Instant::now() >= self.expiry {
            return Err(auth());
        }
        self.attempts -= 1;
        Ok(&self.digits)
    }
    pub fn consume(&mut self) -> io::Result<()> {
        if Instant::now() >= self.expiry {
            return Err(auth());
        }
        self.attempts = 0;
        self.expiry = Instant::now();
        Ok(())
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Pair,
    Reconnect,
}

pub fn preface(socket: &mut impl Read) -> io::Result<Mode> {
    let mut buf = [0; 5];
    socket.read_exact(&mut buf)?;
    match &buf {
        b"PPW1\x01" => Ok(Mode::Pair),
        b"PPW1\x02" => Ok(Mode::Reconnect),
        _ => Err(auth()),
    }
}
fn spake(socket: &mut (impl Read + Write), code: &str, phone: bool) -> io::Result<Key> {
    if code.len() != 6 || !code.bytes().all(|digit| digit.is_ascii_digit()) {
        return Err(auth());
    }
    let password = Password::new(code.as_bytes());
    let phone_id = Party::new(b"pocketperiph-phone");
    let desktop_id = Party::new(b"pocketperiph-desktop");
    let start = if phone {
        Spake2::<Ed25519Group>::start_a
    } else {
        Spake2::<Ed25519Group>::start_b
    };
    let (state, out) = start(&password, &phone_id, &desktop_id);
    let incoming = if phone {
        write_record(socket, &out)?;
        read_sized(socket, Some(33))?
    } else {
        let incoming = read_sized(socket, Some(33))?;
        write_record(socket, &out)?;
        incoming
    };
    let encoded: Key = incoming
        .get(1..)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(auth)?;
    let point = curve25519_dalek::edwards::CompressedEdwardsY(encoded)
        .decompress()
        .ok_or_else(auth)?;
    if !point.is_torsion_free() || point.is_small_order() || point.compress().to_bytes() != encoded
    {
        return Err(auth());
    }
    state
        .finish(&incoming)
        .map_err(|_| auth())?
        .try_into()
        .map_err(|_| auth())
}
fn noise(
    id: &Identity,
    psk: Option<&Key>,
    peer: Option<&Key>,
    phone: bool,
) -> io::Result<HandshakeState> {
    let (pattern, prologue) = if psk.is_some() {
        (
            "Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s",
            b"pocketperiph-pair-v1".as_slice(),
        )
    } else {
        (
            "Noise_IK_25519_ChaChaPoly_BLAKE2s",
            b"pocketperiph-v1".as_slice(),
        )
    };
    let mut builder = Builder::new(pattern.parse().map_err(|_| auth())?)
        .local_private_key(id.secret())
        .and_then(|builder| builder.prologue(prologue))
        .map_err(|_| auth())?;
    if let Some(key) = psk {
        builder = builder.psk(3, key).map_err(|_| auth())?;
    }
    if let Some(key) = peer {
        validate_public(key)?;
        builder = builder.remote_public_key(key).map_err(|_| auth())?;
    }
    if phone {
        builder.build_initiator()
    } else {
        builder.build_responder()
    }
    .map_err(|_| auth())
}
fn send(state: &mut HandshakeState, socket: &mut impl Write) -> io::Result<()> {
    let mut out = [0; 128];
    let size = state.write_message(&[], &mut out).map_err(|_| auth())?;
    write_record(socket, &out[..size])
}
fn validate_public(key: &Key) -> io::Result<()> {
    if MontgomeryPoint(*key).mul_clamped([0; 32]).to_bytes() == [0; 32] {
        Err(auth())
    } else {
        Ok(())
    }
}
fn recv(
    state: &mut HandshakeState,
    socket: &mut impl Read,
    size: usize,
    ephemeral: bool,
) -> io::Result<()> {
    let message = read_sized(socket, Some(size))?;
    if ephemeral {
        validate_public(
            message
                .get(..32)
                .and_then(|prefix| prefix.try_into().ok())
                .ok_or_else(auth)?,
        )?;
    }
    state.read_message(&message, &mut []).map_err(|_| auth())?;
    Ok(())
}
fn remote(state: &HandshakeState) -> io::Result<Key> {
    let key = state
        .get_remote_static()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(auth)?;
    validate_public(&key)?;
    Ok(key)
}
fn cipher(state: HandshakeState) -> io::Result<Cipher> {
    Ok(Cipher(state.into_transport_mode().map_err(|_| auth())?))
}

pub fn pair<T: Read + Write>(
    mut socket: T,
    id: &Identity,
    code: &str,
) -> io::Result<Provisional<T>> {
    socket.write_all(b"PPW1\x01")?;
    let psk = spake(&mut socket, code, true)?;
    let mut state = noise(id, Some(&psk), None, true)?;
    send(&mut state, &mut socket)?;
    recv(&mut state, &mut socket, 96, true)?;
    send(&mut state, &mut socket)?;
    Ok(Provisional {
        peer: remote(&state)?,
        cipher: cipher(state)?,
        socket,
    })
}
pub struct Provisional<T> {
    peer: Key,
    cipher: Cipher,
    socket: T,
}
impl<T: Read + Write> Provisional<T> {
    pub fn send_hello(&mut self, frame: &[u8]) -> io::Result<()> {
        write_record(&mut self.socket, &self.cipher.encrypt(frame)?)
    }
    pub fn confirm(mut self) -> io::Result<(SecureStream<T>, Key, String)> {
        let record = read_record(&mut self.socket).map_err(|_| auth())?;
        let plain = self.cipher.decrypt(&record).map_err(|_| auth())?;
        let (name, used) = ack(&plain)?;
        Ok((
            SecureStream::with_pending(self.socket, self.cipher, &plain[used..]),
            self.peer,
            name,
        ))
    }
    #[cfg(feature = "android")]
    pub(crate) fn into_pending(self) -> (Key, Cipher) {
        (self.peer, self.cipher)
    }
}
pub(crate) fn ack(plain: &[u8]) -> io::Result<(String, usize)> {
    use pocketperiph_proto::{Channel, ControlMessage, Frame, HelloStatus, Role, PROTOCOL_VERSION};
    let (frame, used) = Frame::decode(plain).map_err(|_| auth())?.ok_or_else(auth)?;
    if frame.channel == Channel::Control {
        if let ControlMessage::HelloAck {
            status: HelloStatus::Ok,
            role: Role::Desktop,
            proto_version: PROTOCOL_VERSION,
            name,
        } = ControlMessage::decode(&frame.payload).map_err(|_| auth())?
        {
            return Ok((name, used));
        }
    }
    Err(auth())
}
pub fn reconnect<T: Read + Write>(
    mut socket: T,
    id: &Identity,
    peer: &Key,
) -> io::Result<SecureStream<T>> {
    socket.write_all(b"PPW1\x02")?;
    let mut state = noise(id, None, Some(peer), true)?;
    send(&mut state, &mut socket)?;
    recv(&mut state, &mut socket, 48, true)?;
    Ok(SecureStream::new(socket, cipher(state)?))
}
pub fn accept_pair<T: Read + Write>(
    mut socket: T,
    id: &Identity,
    code: &mut PairingCode,
) -> io::Result<(SecureStream<T>, Key)> {
    let psk = spake(&mut socket, code.attempt()?, false)?;
    let mut state = noise(id, Some(&psk), None, false)?;
    recv(&mut state, &mut socket, 48, true)?;
    send(&mut state, &mut socket)?;
    recv(&mut state, &mut socket, 64, false)?;
    code.consume()?;
    let key = remote(&state)?;
    Ok((SecureStream::new(socket, cipher(state)?), key))
}

pub fn accept_reconnect<T: Read + Write>(
    mut socket: T,
    id: &Identity,
    known: impl FnOnce(&Key) -> bool,
) -> io::Result<(SecureStream<T>, Key)> {
    let mut state = noise(id, None, None, false)?;
    recv(&mut state, &mut socket, 96, true)?;
    let key = remote(&state)?;
    if !known(&key) {
        return Err(auth());
    }
    send(&mut state, &mut socket)?;
    Ok((SecureStream::new(socket, cipher(state)?), key))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expired_code_cannot_start_or_complete() {
        let mut code = PairingCode::generate().unwrap();
        code.expiry = Instant::now();
        assert!(code.attempt().is_err());
        assert!(code.consume().is_err());
    }
}
