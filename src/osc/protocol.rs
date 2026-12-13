use super::*;

/// Parses an OSC packet into an engine action.
pub(super) fn parse_osc_request(packet: &[u8]) -> Result<Action, String> {
    let (address, next) =
        parse_osc_string(packet, 0).ok_or_else(|| "Malformed OSC address".to_string())?;
    let (type_tags, arg_offset) = parse_osc_string(packet, next)
        .ok_or_else(|| "Malformed OSC type tag string".to_string())?;
    if !type_tags.starts_with(',') {
        return Err("OSC type tag string must start with ','".to_string());
    }

    let args = OscArgs {
        packet,
        type_tags: &type_tags.as_bytes()[1..],
        offset: arg_offset,
    };

    dispatch_address(&address, args)
}

pub(super) fn parse_osc_string(packet: &[u8], offset: usize) -> Option<(String, usize)> {
    if offset >= packet.len() {
        return None;
    }
    let end = packet[offset..].iter().position(|byte| *byte == 0)? + offset;
    let value = std::str::from_utf8(&packet[offset..end]).ok()?.to_string();
    let next = (end + 4) & !3;
    if next > packet.len() {
        return None;
    }
    Some((value, next))
}

pub(super) struct OscArgs<'a> {
    packet: &'a [u8],
    type_tags: &'a [u8],
    offset: usize,
}

impl<'a> OscArgs<'a> {
    pub(super) fn is_empty(&self) -> bool {
        self.type_tags.is_empty()
    }

    pub(super) fn ensure_tag(&mut self, expected: u8) -> Result<(), String> {
        let tag = self
            .type_tags
            .first()
            .copied()
            .ok_or("Missing OSC argument")?;
        if tag != expected {
            return Err(format!(
                "Expected OSC argument type '{}', got '{}'",
                expected as char, tag as char
            ));
        }
        self.type_tags = &self.type_tags[1..];
        Ok(())
    }

    pub(super) fn next_string(&mut self) -> Result<String, String> {
        self.ensure_tag(b's')?;
        let (value, next) = parse_osc_string(self.packet, self.offset)
            .ok_or_else(|| "Malformed OSC string argument".to_string())?;
        self.offset = next;
        Ok(value)
    }

    pub(super) fn next_int(&mut self) -> Result<i32, String> {
        self.ensure_tag(b'i')?;
        if self.offset.saturating_add(4) > self.packet.len() {
            return Err("Truncated OSC int argument".to_string());
        }
        let value = i32::from_be_bytes([
            self.packet[self.offset],
            self.packet[self.offset + 1],
            self.packet[self.offset + 2],
            self.packet[self.offset + 3],
        ]);
        self.offset += 4;
        Ok(value)
    }

    pub(super) fn next_float(&mut self) -> Result<f32, String> {
        self.ensure_tag(b'f')?;
        if self.offset.saturating_add(4) > self.packet.len() {
            return Err("Truncated OSC float argument".to_string());
        }
        let value = f32::from_be_bytes([
            self.packet[self.offset],
            self.packet[self.offset + 1],
            self.packet[self.offset + 2],
            self.packet[self.offset + 3],
        ]);
        self.offset += 4;
        Ok(value)
    }

    pub(super) fn next_double_or_float(&mut self) -> Result<f64, String> {
        let tag = self
            .type_tags
            .first()
            .copied()
            .ok_or("Missing OSC argument")?;
        match tag {
            b'd' => {
                self.type_tags = &self.type_tags[1..];
                if self.offset.saturating_add(8) > self.packet.len() {
                    return Err("Truncated OSC double argument".to_string());
                }
                let value = f64::from_be_bytes([
                    self.packet[self.offset],
                    self.packet[self.offset + 1],
                    self.packet[self.offset + 2],
                    self.packet[self.offset + 3],
                    self.packet[self.offset + 4],
                    self.packet[self.offset + 5],
                    self.packet[self.offset + 6],
                    self.packet[self.offset + 7],
                ]);
                self.offset += 8;
                Ok(value)
            }
            b'f' => Ok(self.next_float()? as f64),
            _ => Err(format!("Expected double or float, got '{}'", tag as char)),
        }
    }

    pub(super) fn next_bool(&mut self) -> Result<bool, String> {
        let tag = self
            .type_tags
            .first()
            .copied()
            .ok_or("Missing OSC argument")?;
        match tag {
            b'T' => {
                self.type_tags = &self.type_tags[1..];
                Ok(true)
            }
            b'F' => {
                self.type_tags = &self.type_tags[1..];
                Ok(false)
            }
            b'i' => Ok(self.next_int()? != 0),
            _ => Err(format!("Expected bool (T/F/i), got '{}'", tag as char)),
        }
    }
}

// ---------------------------------------------------------------------------
// OSC packet encoding for replies
// ---------------------------------------------------------------------------
