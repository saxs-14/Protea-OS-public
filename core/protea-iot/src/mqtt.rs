//! MQTT 3.1.1 packets: the subset a home-automation client needs.
//!
//! Decoding is streaming ([`decode`] says how many bytes it used, or that
//! it needs more) and bounded ([`MAX_PACKET`]), so a broken or hostile
//! broker cannot make Protea allocate without limit.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Packet {
    Connect {
        client_id: String,
        username: Option<String>,
        password: Option<Vec<u8>>,
        keep_alive_secs: u16,
    },
    ConnAck {
        session_present: bool,
        return_code: u8,
    },
    Publish {
        topic: String,
        payload: Vec<u8>,
        qos: u8,
        retain: bool,
        packet_id: Option<u16>,
    },
    PubAck(u16),
    Subscribe {
        packet_id: u16,
        filters: Vec<(String, u8)>,
    },
    SubAck {
        packet_id: u16,
        return_codes: Vec<u8>,
    },
    PingReq,
    PingResp,
    Disconnect,
}

/// Largest packet Protea accepts (home-automation messages are tiny).
pub const MAX_PACKET: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    Malformed(&'static str),
    TooLarge(usize),
    Unsupported(u8),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecodeError::Malformed(why) => write!(f, "malformed MQTT packet: {why}"),
            DecodeError::TooLarge(n) => write!(f, "MQTT packet of {n} bytes is too large"),
            DecodeError::Unsupported(t) => write!(f, "unsupported MQTT packet type {t}"),
        }
    }
}

fn put_str(out: &mut Vec<u8>, s: &[u8]) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s);
}

fn put_remaining_length(out: &mut Vec<u8>, mut len: usize) {
    loop {
        let mut byte = (len % 128) as u8;
        len /= 128;
        if len > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if len == 0 {
            break;
        }
    }
}

pub fn encode(packet: &Packet) -> Vec<u8> {
    let (header, body): (u8, Vec<u8>) = match packet {
        Packet::Connect {
            client_id,
            username,
            password,
            keep_alive_secs,
        } => {
            let mut body = Vec::new();
            put_str(&mut body, b"MQTT");
            body.push(4); // protocol level 3.1.1
            let mut flags = 0x02; // clean session
            if username.is_some() {
                flags |= 0x80;
            }
            if password.is_some() {
                flags |= 0x40;
            }
            body.push(flags);
            body.extend_from_slice(&keep_alive_secs.to_be_bytes());
            put_str(&mut body, client_id.as_bytes());
            if let Some(user) = username {
                put_str(&mut body, user.as_bytes());
            }
            if let Some(pass) = password {
                put_str(&mut body, pass);
            }
            (0x10, body)
        }
        Packet::ConnAck {
            session_present,
            return_code,
        } => (0x20, vec![u8::from(*session_present), *return_code]),
        Packet::Publish {
            topic,
            payload,
            qos,
            retain,
            packet_id,
        } => {
            let mut body = Vec::new();
            put_str(&mut body, topic.as_bytes());
            if *qos > 0 {
                body.extend_from_slice(&packet_id.unwrap_or(1).to_be_bytes());
            }
            body.extend_from_slice(payload);
            (0x30 | (qos & 0x03) << 1 | u8::from(*retain), body)
        }
        Packet::PubAck(id) => (0x40, id.to_be_bytes().to_vec()),
        Packet::Subscribe { packet_id, filters } => {
            let mut body = packet_id.to_be_bytes().to_vec();
            for (filter, qos) in filters {
                put_str(&mut body, filter.as_bytes());
                body.push(*qos);
            }
            (0x82, body)
        }
        Packet::SubAck {
            packet_id,
            return_codes,
        } => {
            let mut body = packet_id.to_be_bytes().to_vec();
            body.extend_from_slice(return_codes);
            (0x90, body)
        }
        Packet::PingReq => (0xC0, Vec::new()),
        Packet::PingResp => (0xD0, Vec::new()),
        Packet::Disconnect => (0xE0, Vec::new()),
    };
    let mut out = vec![header];
    put_remaining_length(&mut out, body.len());
    out.extend(body);
    out
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn u8(&mut self) -> Result<u8, DecodeError> {
        let b = *self
            .data
            .get(self.at)
            .ok_or(DecodeError::Malformed("short packet"))?;
        self.at += 1;
        Ok(b)
    }

    fn u16(&mut self) -> Result<u16, DecodeError> {
        Ok(u16::from_be_bytes([self.u8()?, self.u8()?]))
    }

    fn bytes(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let end = self
            .at
            .checked_add(n)
            .ok_or(DecodeError::Malformed("length"))?;
        let slice = self
            .data
            .get(self.at..end)
            .ok_or(DecodeError::Malformed("short packet"))?;
        self.at = end;
        Ok(slice)
    }

    fn string(&mut self) -> Result<String, DecodeError> {
        let n = self.u16()? as usize;
        let raw = self.bytes(n)?;
        let s = std::str::from_utf8(raw).map_err(|_| DecodeError::Malformed("not UTF-8"))?;
        if s.contains('\0') {
            return Err(DecodeError::Malformed("NUL in string"));
        }
        Ok(s.to_string())
    }

    fn rest(&mut self) -> &'a [u8] {
        let rest = &self.data[self.at..];
        self.at = self.data.len();
        rest
    }

    fn done(&self) -> Result<(), DecodeError> {
        if self.at == self.data.len() {
            Ok(())
        } else {
            Err(DecodeError::Malformed("trailing bytes"))
        }
    }
}

/// Decodes one packet from the front of `buffer`. `Ok(None)` means more
/// bytes are needed; otherwise returns the packet and how many bytes it
/// used.
pub fn decode(buffer: &[u8]) -> Result<Option<(Packet, usize)>, DecodeError> {
    let Some(&header) = buffer.first() else {
        return Ok(None);
    };
    let mut length = 0usize;
    let mut multiplier = 1usize;
    let mut index = 1;
    loop {
        let Some(&byte) = buffer.get(index) else {
            return Ok(None);
        };
        length += (byte & 0x7F) as usize * multiplier;
        index += 1;
        if byte & 0x80 == 0 {
            break;
        }
        multiplier *= 128;
        if index > 4 {
            return Err(DecodeError::Malformed("remaining length over 4 bytes"));
        }
    }
    if length > MAX_PACKET {
        return Err(DecodeError::TooLarge(length));
    }
    let total = index + length;
    if buffer.len() < total {
        return Ok(None);
    }
    let mut r = Reader {
        data: &buffer[index..total],
        at: 0,
    };
    let flags = header & 0x0F;
    let packet = match header >> 4 {
        1 => {
            if r.string()? != "MQTT" || r.u8()? != 4 {
                return Err(DecodeError::Malformed("not MQTT 3.1.1"));
            }
            let connect_flags = r.u8()?;
            let keep_alive_secs = r.u16()?;
            let client_id = r.string()?;
            if connect_flags & 0x04 != 0 {
                return Err(DecodeError::Malformed("will messages are not supported"));
            }
            let username = (connect_flags & 0x80 != 0)
                .then(|| r.string())
                .transpose()?;
            let password = if connect_flags & 0x40 != 0 {
                let n = r.u16()? as usize;
                Some(r.bytes(n)?.to_vec())
            } else {
                None
            };
            Packet::Connect {
                client_id,
                username,
                password,
                keep_alive_secs,
            }
        }
        2 => Packet::ConnAck {
            session_present: r.u8()? & 1 == 1,
            return_code: r.u8()?,
        },
        3 => {
            let qos = (flags >> 1) & 0x03;
            if qos == 3 {
                return Err(DecodeError::Malformed("QoS 3"));
            }
            let topic = r.string()?;
            if topic.contains(['+', '#']) {
                return Err(DecodeError::Malformed("wildcard in a published topic"));
            }
            let packet_id = (qos > 0).then(|| r.u16()).transpose()?;
            Packet::Publish {
                topic,
                payload: r.rest().to_vec(),
                qos,
                retain: flags & 1 == 1,
                packet_id,
            }
        }
        4 => Packet::PubAck(r.u16()?),
        8 => {
            let packet_id = r.u16()?;
            let mut filters = Vec::new();
            while r.at < r.data.len() {
                filters.push((r.string()?, r.u8()? & 0x03));
            }
            Packet::Subscribe { packet_id, filters }
        }
        9 => Packet::SubAck {
            packet_id: r.u16()?,
            return_codes: r.rest().to_vec(),
        },
        12 => Packet::PingReq,
        13 => Packet::PingResp,
        14 => Packet::Disconnect,
        other => return Err(DecodeError::Unsupported(other)),
    };
    r.done()?;
    Ok(Some((packet, total)))
}

/// MQTT topic matching: `+` matches one level, `#` (last) matches the rest.
/// Wildcards at the first level do not match `$SYS`-style topics.
pub fn topic_matches(filter: &str, topic: &str) -> bool {
    if topic.starts_with('$') && (filter.starts_with('+') || filter.starts_with('#')) {
        return false;
    }
    let mut topic_levels = topic.split('/');
    for level in filter.split('/') {
        match level {
            "#" => return true,
            "+" => {
                if topic_levels.next().is_none() {
                    return false;
                }
            }
            exact => {
                if topic_levels.next() != Some(exact) {
                    return false;
                }
            }
        }
    }
    topic_levels.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_bytes() {
        assert_eq!(encode(&Packet::PingReq), [0xC0, 0x00]);
        let connect = encode(&Packet::Connect {
            client_id: "pc".into(),
            username: None,
            password: None,
            keep_alive_secs: 60,
        });
        assert_eq!(
            connect,
            [0x10, 14, 0, 4, b'M', b'Q', b'T', b'T', 4, 0x02, 0, 60, 0, 2, b'p', b'c']
        );
        let publish = encode(&Packet::Publish {
            topic: "a/b".into(),
            payload: b"ON".to_vec(),
            qos: 1,
            retain: true,
            packet_id: Some(7),
        });
        assert_eq!(publish, [0x33, 9, 0, 3, b'a', b'/', b'b', 0, 7, b'O', b'N']);
    }

    #[test]
    fn round_trips() {
        let packets = [
            Packet::Connect {
                client_id: "protea".into(),
                username: Some("home".into()),
                password: Some(b"secret".to_vec()),
                keep_alive_secs: 30,
            },
            Packet::ConnAck {
                session_present: false,
                return_code: 0,
            },
            Packet::Publish {
                topic: "stat/geyser/POWER".into(),
                payload: vec![0; 300],
                qos: 0,
                retain: false,
                packet_id: None,
            },
            Packet::PubAck(9),
            Packet::Subscribe {
                packet_id: 2,
                filters: vec![("stat/+/POWER".into(), 1)],
            },
            Packet::SubAck {
                packet_id: 2,
                return_codes: vec![1],
            },
            Packet::PingResp,
            Packet::Disconnect,
        ];
        for packet in packets {
            let bytes = encode(&packet);
            assert_eq!(decode(&bytes).unwrap(), Some((packet, bytes.len())));
        }
    }

    #[test]
    fn streaming_and_limits() {
        let bytes = encode(&Packet::Publish {
            topic: "t".into(),
            payload: vec![1; 200],
            qos: 0,
            retain: false,
            packet_id: None,
        });
        for cut in 0..bytes.len() {
            assert_eq!(decode(&bytes[..cut]).unwrap(), None);
        }
        let mut two = bytes.clone();
        two.extend(encode(&Packet::PingReq));
        let (_, used) = decode(&two).unwrap().unwrap();
        assert_eq!(decode(&two[used..]).unwrap().unwrap().0, Packet::PingReq);

        assert!(matches!(
            decode(&[0x30, 0xFF, 0xFF, 0xFF, 0x7F]),
            Err(DecodeError::TooLarge(_))
        ));
        assert!(decode(&[0x30, 0xFF, 0xFF, 0xFF, 0xFF, 0x01]).is_err());
        assert!(matches!(
            decode(&[0xF0, 0x00]),
            Err(DecodeError::Unsupported(15))
        ));
        // A published topic with a wildcard, and trailing bytes.
        assert!(decode(&[0x30, 3, 0, 1, b'#']).is_err());
        assert!(decode(&[0x40, 3, 0, 1, 9]).is_err());
    }

    #[test]
    fn topic_wildcards() {
        assert!(topic_matches("stat/+/POWER", "stat/geyser/POWER"));
        assert!(!topic_matches("stat/+/POWER", "stat/geyser/STATE"));
        assert!(!topic_matches("stat/+", "stat/a/b"));
        assert!(topic_matches("stat/#", "stat/a/b"));
        assert!(topic_matches("stat/#", "stat"));
        assert!(topic_matches("#", "anything/at/all"));
        assert!(!topic_matches("#", "$SYS/broker/load"));
        assert!(topic_matches("$SYS/#", "$SYS/broker/load"));
        assert!(!topic_matches("a/b", "a/b/c"));
    }
}
