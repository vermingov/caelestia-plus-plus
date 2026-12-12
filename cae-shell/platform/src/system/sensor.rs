//! Read a single sysfs attribute. Typical values fit on the stack. A
//! short read, an unusually long field or a missing newline must not
//! silently truncate a value.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::str::FromStr;

pub(super) fn read<T>(path: impl AsRef<Path>, parse: impl FnOnce(&str) -> T) -> io::Result<T> {
    let mut file = File::open(path)?;
    // Include room to detect EOF after a whole 4 KiB page.
    let mut buffer = [0; 4096 + 1];
    let mut used = 0;
    while used < buffer.len() {
        match file.read(&mut buffer[used..]) {
            Ok(0) => break,
            Ok(n) => used += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    let mut long;
    let bytes = if used == buffer.len() {
        long = buffer.to_vec();
        file.read_to_end(&mut long)?;
        &long[..]
    } else {
        &buffer[..used]
    };
    let value = std::str::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    Ok(parse(value.trim()))
}

pub(super) fn number<T: FromStr>(path: impl AsRef<Path>) -> Option<T> {
    read(path, |value| value.parse().ok()).ok()?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_values_and_larger_attributes_are_read_in_full() {
        let directory = std::env::temp_dir().join(format!("cae-attribute-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("temperature");
        for padding in [0, 4095, 4096, 4097, 8192] {
            std::fs::write(&path, format!("{}-12345\n", " ".repeat(padding))).unwrap();
            assert_eq!(number::<i64>(&path), Some(-12345));
        }
        std::fs::write(&path, b"42\xff").unwrap();
        assert_eq!(read(&path, |_| ()).unwrap_err().kind(), io::ErrorKind::InvalidData);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read(&path, |_| ()).unwrap_err().kind(), io::ErrorKind::NotFound);
        std::fs::remove_dir(directory).unwrap();
    }
}
