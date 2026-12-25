//! Codex writes one JSON message per line.

use super::{Error, Result};
use std::io::{BufRead, Read};

/// The longest line accepted. Answers to the startup checks are the largest.
pub(crate) const MAX: usize = 1 << 20;

/// Read one line, without its newline. The end of the output is an error, even
/// in the middle of a line.
pub(super) fn read(input: &mut impl BufRead) -> Result<Vec<u8>> {
    let mut line = Vec::new();
    input
        .take(MAX as u64 + 1)
        .read_until(b'\n', &mut line)
        .map_err(|_| Error::Exited)?;
    if line.pop_if(|last| *last == b'\n').is_some() {
        Ok(line)
    } else if line.len() > MAX {
        Err(Error::TooLarge)
    } else {
        Err(Error::Exited)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;

    /// Hands out one byte at a time, like the worst possible pipe.
    struct Trickle<'a>(&'a [u8]);

    impl Read for Trickle<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let count = buffer.len().min(1);
            self.0.read(&mut buffer[..count])
        }
    }

    fn read_all(input: impl Read) -> (Vec<Vec<u8>>, Error) {
        let mut input = BufReader::with_capacity(7, input);
        let mut lines = Vec::new();
        loop {
            match read(&mut input) {
                Ok(line) => lines.push(line),
                Err(end) => return (lines, end),
            }
        }
    }

    #[test]
    fn lines_do_not_depend_on_how_bytes_arrive() {
        let input = "{\"a\":\"caf\u{e9} \u{1f4e8}\"}\n\n{\"b\":2}\r\n{\"cut\":".as_bytes();
        let whole = read_all(input);
        assert_eq!(whole, read_all(Trickle(input)));
        let (lines, end) = whole;
        assert_eq!(lines[0], "{\"a\":\"caf\u{e9} \u{1f4e8}\"}".as_bytes());
        assert_eq!(lines[1..], [b"".to_vec(), b"{\"b\":2}\r".to_vec()]);
        // A final line without its newline was cut off, so it is dropped.
        assert_eq!(end, Error::Exited);
    }

    #[test]
    fn a_line_stops_at_the_limit() {
        let mut input = vec![b'x'; MAX];
        input.push(b'\n');
        assert_eq!(read(&mut &input[..]).unwrap().len(), MAX);
        input.insert(0, b'x');
        assert_eq!(read(&mut &input[..]), Err(Error::TooLarge));
        // A line that never ends is refused without being read to the end.
        let mut endless = BufReader::new(std::io::repeat(b'x'));
        assert_eq!(read(&mut endless), Err(Error::TooLarge));
    }
}
