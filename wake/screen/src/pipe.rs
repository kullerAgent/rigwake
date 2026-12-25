//! The pipes between the core and a part (the face, the ask), in the split build: both builds that
//! have a core. Design: docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md,
//! "The pipe".
//!
//! A pipe is one way. A part gets two: one it reads as its standard input, one it writes as its
//! standard output. They are made here with the standard library's `std::io::pipe()`, the only pipe
//! call in the crate. Each line is one message, at most `parts::MOST` bytes before its `\n`; a line
//! that is longer, or not text, ends the pipe it came on, and nothing after it is read.

use std::io::{self, BufRead as _, BufReader, PipeReader, PipeWriter, Read, Write};

use crate::parts::MOST;

/// The core's ends of a part's two pipes.
pub struct CoreEnds {
    /// What the part writes, for the core to read.
    pub reads: PipeReader,
    /// What the core writes, for the part to read.
    pub writes: PipeWriter,
}

/// The part's ends, handed to it as its standard input and output when it starts. The core keeps
/// none of them after the start.
pub struct PartEnds {
    /// Its standard input.
    pub reads: PipeReader,
    /// Its standard output.
    pub writes: PipeWriter,
}

/// A part's two pipes: the core's ends and the part's.
pub fn pair() -> io::Result<(CoreEnds, PartEnds)> {
    let (part_reads, core_writes) = io::pipe()?;
    let (core_reads, part_writes) = io::pipe()?;
    Ok((CoreEnds { reads: core_reads, writes: core_writes }, PartEnds { reads: part_reads, writes: part_writes }))
}

/// Why reading a pipe stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The other side closed it, at a line's end.
    Ended,
    /// It closed in the middle of a line: that piece is not read.
    Cut,
    /// A line over `MOST` bytes.
    Long,
    /// A line that is not text.
    NotText,
    /// The reader said to stop.
    Told,
    /// Reading failed.
    Failed,
}

/// Reads `from` line by line, each handed to `each` without its `\n`, until the pipe ends, a line
/// is bad, or `each` says false. Never holds more than one line of `MOST` bytes and its end.
pub fn lines(from: impl Read, mut each: impl FnMut(&str) -> bool) -> Stop {
    let mut from = BufReader::new(from);
    let mut line = Vec::with_capacity(MOST + 1);
    loop {
        line.clear();
        // At most MOST bytes and the line's end: a longer line stops here, unread past that.
        let limit = u64::try_from(MOST + 1).unwrap_or(u64::MAX);
        let read = (&mut from).take(limit).read_until(b'\n', &mut line);
        match read {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Stop::Failed,
            Ok(0) => return Stop::Ended,
            Ok(_) => {}
        }
        if line.last() != Some(&b'\n') {
            return if line.len() > MOST { Stop::Long } else { Stop::Cut };
        }
        line.pop();
        let Ok(text) = std::str::from_utf8(&line) else {
            return Stop::NotText;
        };
        if !each(text) {
            return Stop::Told;
        }
    }
}

/// Writes one line, its `\n` after it, and flushes. A line over `MOST` bytes, or with a line end in
/// it, is not written.
pub fn write_line(to: &mut impl Write, line: &str) -> io::Result<()> {
    if line.len() > MOST || line.contains('\n') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not one line of at most 1 KB"));
    }
    let mut bytes = Vec::with_capacity(line.len() + 1);
    bytes.extend_from_slice(line.as_bytes());
    bytes.push(b'\n');
    to.write_all(&bytes)?;
    to.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_all(bytes: &[u8]) -> (Vec<String>, Stop) {
        let mut got = Vec::new();
        let stop = lines(bytes, |line| {
            got.push(line.to_string());
            true
        });
        (got, stop)
    }

    #[test]
    fn lines_are_read_to_the_pipes_end() {
        assert_eq!(read_all(b""), (vec![], Stop::Ended));
        assert_eq!(read_all(b"{\"y\":\"lock\"}\n{\"y\":\"sleep\"}\n"), (vec!["{\"y\":\"lock\"}".into(), "{\"y\":\"sleep\"}".into()], Stop::Ended));
        // A piece after the last line end is not a line.
        assert_eq!(read_all(b"a\nb"), (vec!["a".into()], Stop::Cut));
    }

    #[test]
    fn a_line_over_1_kb_or_not_text_ends_the_pipe_and_nothing_after_it_is_read() {
        let mut bytes = vec![b'x'; MOST];
        bytes.push(b'\n');
        let (got, stop) = read_all(&bytes);
        assert_eq!((got.len(), got[0].len(), stop), (1, MOST, Stop::Ended));
        let mut bytes = vec![b'x'; MOST + 1];
        bytes.extend_from_slice(b"\nafter\n");
        assert_eq!(read_all(&bytes), (vec![], Stop::Long));
        assert_eq!(read_all(b"good\n\xff\xfe\nafter\n"), (vec!["good".into()], Stop::NotText));
    }

    #[test]
    fn the_reader_may_stop() {
        let mut count = 0;
        let stop = lines(&b"a\nb\nc\n"[..], |_| {
            count += 1;
            count < 2
        });
        assert_eq!((count, stop), (2, Stop::Told));
    }

    #[test]
    fn a_line_is_written_whole_with_its_end() {
        let mut out = Vec::new();
        write_line(&mut out, "{\"y\":\"lock\"}").unwrap();
        assert_eq!(out, b"{\"y\":\"lock\"}\n");
        assert!(write_line(&mut out, &"x".repeat(MOST + 1)).is_err());
        assert!(write_line(&mut out, "a\nb").is_err());
        assert_eq!(out, b"{\"y\":\"lock\"}\n");
    }
}
