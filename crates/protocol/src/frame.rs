use std::io::{self, Read, Write};

use crate::message::Message;
use crate::{Error, Result};

/// The largest payload accepted. Messages are a few dozen bytes.
pub const MAX_FRAME_LEN: usize = 4096;

pub fn write_frame(writer: &mut impl Write, payload: &[u8]) -> Result<()> {
    if payload.is_empty() {
        return Err(Error::EmptyFrame);
    }
    if payload.len() > MAX_FRAME_LEN {
        return Err(Error::FrameTooLarge(payload.len()));
    }
    let len = u32::try_from(payload.len()).map_err(|_| Error::FrameTooLarge(payload.len()))?;
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(payload);
    writer.write_all(&frame)?;
    writer.flush()?;
    Ok(())
}

/// Reads one frame. Returns `None` when the stream ends cleanly before a new frame.
/// A frame split over several reads is reassembled.
pub fn read_frame(reader: &mut impl Read) -> Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    let mut filled = 0;
    while filled < len.len() {
        match reader.read(&mut len[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()),
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err.into()),
        }
    }

    let len = u32::from_be_bytes(len) as usize;
    if len == 0 {
        return Err(Error::EmptyFrame);
    }
    if len > MAX_FRAME_LEN {
        return Err(Error::FrameTooLarge(len));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    Ok(Some(payload))
}

pub fn write_message<M: Message>(writer: &mut impl Write, message: &M) -> Result<()> {
    write_frame(writer, message.encode().as_bytes())
}

/// Reads and decodes one message; `None` when the stream ends cleanly.
///
/// After [`Error::Malformed`] or [`Error::InvalidUtf8`] the stream is still in sync and the
/// next message can be read. After other errors it must be closed.
pub fn read_message<M: Message>(reader: &mut impl Read) -> Result<Option<M>> {
    let Some(payload) = read_frame(reader)? else {
        return Ok(None);
    };
    let text = String::from_utf8(payload).map_err(|_| Error::InvalidUtf8)?;
    M::decode(&text).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Request;

    /// Returns at most `chunk` bytes per read, like a busy socket.
    struct Trickle<'a> {
        data: &'a [u8],
        chunk: usize,
    }

    impl Read for Trickle<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.chunk.min(buf.len()).min(self.data.len());
            buf[..n].copy_from_slice(&self.data[..n]);
            self.data = &self.data[n..];
            Ok(n)
        }
    }

    #[test]
    fn frames_survive_partial_reads() {
        let mut buf = Vec::new();
        write_message(&mut buf, &Request::Ping).unwrap();
        write_message(&mut buf, &Request::Hello { version: 1 }).unwrap();

        let mut reader = Trickle {
            data: &buf,
            chunk: 1,
        };
        assert_eq!(read_message(&mut reader).unwrap(), Some(Request::Ping));
        assert_eq!(
            read_message(&mut reader).unwrap(),
            Some(Request::Hello { version: 1 })
        );
        assert_eq!(read_message::<Request>(&mut reader).unwrap(), None);
    }

    #[test]
    fn truncated_frame_is_an_error() {
        let mut buf = Vec::new();
        write_frame(&mut buf, b"ping").unwrap();
        buf.pop();
        assert!(matches!(read_frame(&mut buf.as_slice()), Err(Error::Io(_))));
        assert!(matches!(read_frame(&mut &buf[..2]), Err(Error::Io(_))));
    }

    #[test]
    fn oversized_and_empty_frames() {
        assert!(matches!(
            read_frame(&mut &[0, 0, 0x10, 1][..]),
            Err(Error::FrameTooLarge(4097))
        ));
        assert!(matches!(
            read_frame(&mut &[0, 0, 0, 0][..]),
            Err(Error::EmptyFrame)
        ));
        assert!(matches!(
            write_frame(&mut Vec::new(), &[b'a'; MAX_FRAME_LEN + 1]),
            Err(Error::FrameTooLarge(_))
        ));

        // The C++ client sends unframed text such as "7#1#": its first bytes read as a huge length.
        assert!(matches!(
            read_frame(&mut &b"7#1#"[..]),
            Err(Error::FrameTooLarge(_))
        ));
    }

    #[test]
    fn malformed_message_keeps_the_stream_in_sync() {
        let mut buf = Vec::new();
        write_frame(&mut buf, b"launch-missiles").unwrap();
        write_frame(&mut buf, &[0xff, 0xfe]).unwrap();
        write_message(&mut buf, &Request::Ping).unwrap();

        let mut reader = buf.as_slice();
        assert!(matches!(
            read_message::<Request>(&mut reader),
            Err(Error::Malformed { .. })
        ));
        assert!(matches!(
            read_message::<Request>(&mut reader),
            Err(Error::InvalidUtf8)
        ));
        assert_eq!(read_message(&mut reader).unwrap(), Some(Request::Ping));
    }
}
