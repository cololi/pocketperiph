use crate::{ack, pair, reconnect, Cipher, Identity, Key};
use jni::{
    objects::{JByteArray, JObject, JValue},
    sys::{jbyteArray, jlong},
    JNIEnv,
};
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    sync::{
        atomic::{AtomicI64, Ordering},
        LazyLock, Mutex,
    },
};

type Result<T> = io::Result<T>;
fn err(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}
fn boundary<T: Default>(env: &mut JNIEnv, run: impl FnOnce(&mut JNIEnv) -> Result<T>) -> T {
    match run(env) {
        Ok(value) => value,
        Err(error) => {
            if !env.exception_check().unwrap_or(true) {
                let _ = env.throw_new("java/io/IOException", error.to_string());
            }
            T::default()
        }
    }
}
fn array(env: &mut JNIEnv, value: &[u8]) -> Result<jbyteArray> {
    Ok(env.byte_array_from_slice(value).map_err(err)?.into_raw())
}
fn key(env: &mut JNIEnv, bytes: &JByteArray) -> Result<Key> {
    env.convert_byte_array(bytes)
        .map_err(err)?
        .try_into()
        .map_err(|_| err("expected 32-byte key"))
}
#[no_mangle]
pub extern "system" fn Java_dev_pocketperiph_secure_SecureNative_generate(
    mut env: JNIEnv,
    _: JObject,
) -> jbyteArray {
    boundary(&mut env, |env| array(env, Identity::generate()?.secret()))
}
#[no_mangle]
pub extern "system" fn Java_dev_pocketperiph_secure_SecureNative_publicKey(
    mut env: JNIEnv,
    _: JObject,
    secret: JByteArray,
) -> jbyteArray {
    boundary(&mut env, |env| {
        let id = Identity::from_secret(key(env, &secret)?);
        array(env, &id.public_key())
    })
}

struct Streams<'a, 'b, 'c> {
    env: &'a mut JNIEnv<'b>,
    input: JObject<'c>,
    output: JObject<'c>,
}
impl Read for Streams<'_, '_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        let array = self.env.new_byte_array(buf.len() as i32).map_err(err)?;
        let count = self
            .env
            .call_method(&self.input, "read", "([B)I", &[JValue::Object(&array)])
            .and_then(|v| v.i())
            .map_err(err)?;
        if count < 0 {
            return Ok(0);
        }
        let count = count as usize;
        if count > buf.len() {
            return Err(err("invalid read count"));
        }
        let bytes = self.env.convert_byte_array(&array).map_err(err)?;
        buf[..count].copy_from_slice(&bytes[..count]);
        self.env.delete_local_ref(array).map_err(err)?;
        Ok(count)
    }
}
impl Write for Streams<'_, '_, '_> {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        let array = self.env.byte_array_from_slice(buf).map_err(err)?;
        self.env
            .call_method(&self.output, "write", "([B)V", &[JValue::Object(&array)])
            .map_err(err)?;
        self.env.delete_local_ref(array).map_err(err)?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> Result<()> {
        self.env
            .call_method(&self.output, "flush", "()V", &[])
            .map_err(err)?;
        Ok(())
    }
}
struct Entry {
    cipher: Cipher,
    pending: Option<Key>,
}
static TABLE: LazyLock<Mutex<HashMap<i64, Entry>>> = LazyLock::new(Default::default);
static NEXT: AtomicI64 = AtomicI64::new(1);
#[no_mangle]
pub extern "system" fn Java_dev_pocketperiph_secure_SecureNative_open(
    mut env: JNIEnv,
    _: JObject,
    secret: JByteArray,
    credential: JByteArray,
    pairing: jni::sys::jboolean,
    input: JObject,
    output: JObject,
) -> jlong {
    boundary(&mut env, |env| {
        let id = Identity::from_secret(key(env, &secret)?);
        let credential = env.convert_byte_array(credential).map_err(err)?;
        let socket = Streams { env, input, output };
        let entry = if pairing != 0 {
            let (peer, cipher) =
                pair(socket, &id, std::str::from_utf8(&credential).map_err(err)?)?.into_pending();
            Entry {
                cipher,
                pending: Some(peer),
            }
        } else {
            let (_, cipher) = reconnect(
                socket,
                &id,
                &credential.try_into().map_err(|_| err("invalid key"))?,
            )?
            .into_parts();
            Entry {
                cipher,
                pending: None,
            }
        };
        let handle = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| err("handle exhaustion"))?;
        TABLE.lock().map_err(err)?.insert(handle, entry);
        Ok(handle)
    })
}
#[no_mangle]
pub extern "system" fn Java_dev_pocketperiph_secure_SecureNative_record(
    mut env: JNIEnv,
    _: JObject,
    handle: jlong,
    op: i32,
    input: JByteArray,
) -> jbyteArray {
    boundary(&mut env, |env| {
        let data = env.convert_byte_array(input).map_err(err)?;
        let mut table = TABLE.lock().map_err(err)?;
        let entry = table
            .get_mut(&handle)
            .ok_or_else(|| err("closed session"))?;
        let output = match (op, entry.pending) {
            (0, _) => entry.cipher.encrypt(&data)?,
            (1, None) => entry.cipher.decrypt(&data)?,
            (2, Some(peer)) => {
                let plain = entry
                    .cipher
                    .decrypt(&data)
                    .and_then(|plain| ack(&plain).map(|_| plain));
                match plain {
                    Ok(plain) => {
                        entry.pending = None;
                        [peer.as_slice(), &plain].concat()
                    }
                    Err(error) => {
                        table.remove(&handle);
                        return Err(error);
                    }
                }
            }
            _ => return Err(err("invalid session state")),
        };
        array(env, &output)
    })
}
#[no_mangle]
pub extern "system" fn Java_dev_pocketperiph_secure_SecureNative_release(
    mut env: JNIEnv,
    _: JObject,
    handle: jlong,
) {
    boundary(&mut env, |_| {
        TABLE.lock().map_err(err)?.remove(&handle);
        Ok(())
    })
}
