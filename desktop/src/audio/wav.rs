use crate::audio::{Frame, MicSink, FRAME_SAMPLES, SAMPLE_RATE};
use std::{
    fs::File,
    io::{self, Seek, SeekFrom, Write},
    path::Path,
};

pub(crate) struct Wav {
    file: File,
    name: String,
    bytes: u32,
}

impl Wav {
    pub fn new(path: &Path) -> io::Result<Self> {
        let mut wav = Self {
            file: File::create(path)?,
            name: format!("wav:{}", path.display()),
            bytes: 0,
        };
        wav.header()?;
        Ok(wav)
    }

    fn header(&mut self) -> io::Result<()> {
        let mut header = *b"RIFF____WAVEfmt \x10\0\0\0\x01\0\x01\0________\x02\0\x10\0data____";
        header[4..8].copy_from_slice(&(36 + self.bytes).to_le_bytes());
        header[24..28].copy_from_slice(&SAMPLE_RATE.to_le_bytes());
        header[28..32].copy_from_slice(&(2 * SAMPLE_RATE).to_le_bytes());
        header[40..44].copy_from_slice(&self.bytes.to_le_bytes());
        self.file.rewind()?;
        self.file.write_all(&header)?;
        self.file.seek(SeekFrom::End(0))?;
        self.file.flush()
    }
}

impl MicSink for Wav {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn write_frame(&mut self, frame: &Frame) -> io::Result<()> {
        let mut pcm = [0; FRAME_SAMPLES * 2];
        let next = self
            .bytes
            .checked_add(pcm.len() as u32)
            .filter(|bytes| *bytes <= u32::MAX - 36)
            .ok_or_else(|| io::Error::other("WAV size limit"))?;
        for (sample, dest) in frame.iter().zip(pcm.as_chunks_mut::<2>().0) {
            *dest = ((sample * 32768.).round() as i16).to_le_bytes();
        }
        self.file.write_all(&pcm)?;
        self.bytes = next;
        if self.bytes.is_multiple_of(2 * SAMPLE_RATE) {
            self.header()?;
        }
        Ok(())
    }

    fn close(&mut self) -> io::Result<()> {
        self.header()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn patches_header_periodically_and_on_close() {
        let path = std::env::temp_dir().join(format!("pp-header-{}.wav", std::process::id()));
        let mut wav = Wav::new(&path).unwrap();
        for _ in 0..100 {
            wav.write_frame(&[1.; FRAME_SAMPLES]).unwrap();
        }
        let data = std::fs::read(&path).unwrap();
        assert_eq!(&data[40..44], &96000u32.to_le_bytes());
        wav.write_frame(&[-1.; FRAME_SAMPLES]).unwrap();
        wav.close().unwrap();
        drop(wav);
        let data = std::fs::read(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(&data[..4], b"RIFF");
        assert_eq!(&data[4..8], &((data.len() - 8) as u32).to_le_bytes());
        assert_eq!(&data[8..24], b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        assert_eq!(&data[24..28], &48000u32.to_le_bytes());
        assert_eq!(&data[28..32], &96000u32.to_le_bytes());
        assert_eq!(&data[32..40], b"\x02\0\x10\0data");
        assert_eq!(&data[40..44], &96960u32.to_le_bytes());
        assert_eq!(data.len(), 97004);
        assert_eq!(&data[44..46], &i16::MAX.to_le_bytes());
        assert_eq!(&data[97002..], &i16::MIN.to_le_bytes());
    }
}
