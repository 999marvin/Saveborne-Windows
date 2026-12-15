use crate::InspectError;
use std::io::{self, Write};

struct BoundedJson {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for BoundedJson {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self
            .bytes
            .len()
            .checked_add(bytes.len())
            .is_none_or(|length| length > self.limit)
        {
            return Err(io::Error::other("Native result capacity exceeded"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn utf16_result(
    value: &impl serde::Serialize,
    capacity: usize,
) -> Result<Vec<u16>, InspectError> {
    let limit = capacity
        .checked_mul(3)
        .ok_or(InspectError::InvalidArguments)?;
    let bytes = json_bytes(value, limit)?;
    let json = std::str::from_utf8(&bytes).map_err(|_| InspectError::InvalidConfig)?;
    let mut text: Vec<u16> = json.encode_utf16().collect();
    if text.len() >= capacity {
        return Err(InspectError::InvalidConfig);
    }
    text.push(0);
    Ok(text)
}

pub(crate) fn json_bytes(
    value: &impl serde::Serialize,
    limit: usize,
) -> Result<Vec<u8>, InspectError> {
    let mut writer = BoundedJson {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut writer, value).map_err(|_| InspectError::InvalidConfig)?;
    Ok(writer.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_serialization_and_preserves_complete_unicode() {
        let value = vec!["日本語 🕹", "fixture"];
        let text = utf16_result(&value, 128).unwrap();
        assert_eq!(text.last(), Some(&0));
        let decoded = String::from_utf16(&text[..text.len() - 1]).unwrap();
        assert_eq!(
            serde_json::from_str::<Vec<String>>(&decoded).unwrap(),
            value
        );
        assert!(utf16_result(&value, 4).is_err());
        assert!(utf16_result(&"x".repeat(100_000), 1024).is_err());
    }
}
