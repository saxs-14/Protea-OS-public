//! Pairing a phone with a PC, and the encrypted sessions afterwards.
//!
//! 1. The PC shows a QR code: `protea-pair:1:<pc-name>:<address>:<secret>`,
//!    where `<secret>` is 32 random bytes made for this pairing only.
//! 2. The phone scans it and connects to the address. Both run a Noise
//!    `XXpsk3` handshake with the secret as the pre-shared key. Only a
//!    device that saw the QR code knows the secret, so a stranger on the
//!    same Wi-Fi cannot get in or sit in the middle.
//! 3. Each side keeps the other's long-term public key. Later sessions use
//!    Noise `KK`: both keys are already known, nothing needs scanning, and
//!    a device that was not paired cannot connect.
//!
//! All messages after the handshake are encrypted and authenticated with
//! ChaCha20-Poly1305. Transport here is any byte stream; the PC listens on
//! the local network only (see THREAT-MODEL.md).

use rand_core::{OsRng, RngCore};
use snow::{Builder, HandshakeState, TransportState};

pub const PAIRING_PATTERN: &str = "Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s";
pub const SESSION_PATTERN: &str = "Noise_KK_25519_ChaChaPoly_BLAKE2s";
/// Noise's largest message.
pub const MAX_NOISE_MESSAGE: usize = 65_535;

#[derive(Debug)]
pub enum PairingError {
    BadCode(&'static str),
    Noise(snow::Error),
    /// The other side used a different secret (a wrong or stale QR code).
    HandshakeFailed,
}

impl std::fmt::Display for PairingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PairingError::BadCode(why) => write!(f, "not a Protea pairing code: {why}"),
            PairingError::Noise(e) => write!(f, "encryption error: {e}"),
            PairingError::HandshakeFailed => {
                f.write_str("pairing failed: the code does not match this PC")
            }
        }
    }
}

impl From<snow::Error> for PairingError {
    fn from(e: snow::Error) -> Self {
        PairingError::Noise(e)
    }
}

/// A device's long-term key pair, stored in its private state directory.
#[derive(Clone)]
pub struct Identity {
    pub public: Vec<u8>,
    private: Vec<u8>,
}

impl Identity {
    pub fn generate() -> Result<Self, PairingError> {
        let keys = Builder::new(PAIRING_PATTERN.parse()?).generate_keypair()?;
        Ok(Identity {
            public: keys.public,
            private: keys.private,
        })
    }

    pub fn from_private(private: &[u8], public: &[u8]) -> Self {
        Identity {
            public: public.to_vec(),
            private: private.to_vec(),
        }
    }

    pub fn private_bytes(&self) -> &[u8] {
        &self.private
    }
}

/// What the QR code says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingCode {
    pub pc_name: String,
    /// `host:port` on the local network.
    pub address: String,
    pub secret: [u8; 32],
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl PairingCode {
    pub fn new(pc_name: &str, address: &str) -> Self {
        let mut secret = [0u8; 32];
        OsRng.fill_bytes(&mut secret);
        PairingCode {
            pc_name: pc_name.to_string(),
            address: address.to_string(),
            secret,
        }
    }

    /// The text to put in the QR code. The name is percent-encoded so it
    /// cannot contain the `:` separator.
    pub fn to_qr_text(&self) -> String {
        let mut name = String::new();
        for byte in self.pc_name.bytes() {
            if byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' {
                name.push(byte as char);
            } else {
                name.push_str(&format!("%{byte:02X}"));
            }
        }
        format!(
            "protea-pair:1:{name}:{}:{}",
            self.address,
            hex(&self.secret)
        )
    }

    pub fn parse(text: &str) -> Result<Self, PairingError> {
        let rest = text
            .strip_prefix("protea-pair:1:")
            .ok_or(PairingError::BadCode("unknown prefix or version"))?;
        let (name, rest) = rest
            .split_once(':')
            .ok_or(PairingError::BadCode("missing fields"))?;
        let (address, secret) = rest
            .rsplit_once(':')
            .ok_or(PairingError::BadCode("missing fields"))?;
        let mut decoded = Vec::new();
        let bytes = name.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                let pair = name
                    .get(i + 1..i + 3)
                    .ok_or(PairingError::BadCode("bad name"))?;
                decoded.push(
                    u8::from_str_radix(pair, 16).map_err(|_| PairingError::BadCode("bad name"))?,
                );
                i += 3;
            } else {
                decoded.push(bytes[i]);
                i += 1;
            }
        }
        let pc_name = String::from_utf8(decoded).map_err(|_| PairingError::BadCode("bad name"))?;
        if !address.contains(':') || address.len() > 64 {
            return Err(PairingError::BadCode("bad address"));
        }
        if secret.len() != 64 {
            return Err(PairingError::BadCode("bad secret"));
        }
        let mut key = [0u8; 32];
        for (i, slot) in key.iter_mut().enumerate() {
            *slot = u8::from_str_radix(&secret[2 * i..2 * i + 2], 16)
                .map_err(|_| PairingError::BadCode("bad secret"))?;
        }
        Ok(PairingCode {
            pc_name,
            address: address.to_string(),
            secret: key,
        })
    }
}

/// One side of a handshake in progress.
pub struct Handshake {
    state: HandshakeState,
}

impl Handshake {
    /// The PC (shows the code, answers) or the phone (scans, starts).
    pub fn pairing(
        identity: &Identity,
        code: &PairingCode,
        initiator: bool,
    ) -> Result<Self, PairingError> {
        let builder = Builder::new(PAIRING_PATTERN.parse()?)
            .local_private_key(&identity.private)
            .psk(3, &code.secret);
        let state = if initiator {
            builder.build_initiator()?
        } else {
            builder.build_responder()?
        };
        Ok(Handshake { state })
    }

    /// A session between devices that paired before.
    pub fn session(
        identity: &Identity,
        peer_public: &[u8],
        initiator: bool,
    ) -> Result<Self, PairingError> {
        let builder = Builder::new(SESSION_PATTERN.parse()?)
            .local_private_key(&identity.private)
            .remote_public_key(peer_public);
        let state = if initiator {
            builder.build_initiator()?
        } else {
            builder.build_responder()?
        };
        Ok(Handshake { state })
    }

    pub fn is_finished(&self) -> bool {
        self.state.is_handshake_finished()
    }

    pub fn is_my_turn(&self) -> bool {
        self.state.is_my_turn()
    }

    /// The next handshake message to send.
    pub fn write(&mut self) -> Result<Vec<u8>, PairingError> {
        let mut buffer = vec![0u8; MAX_NOISE_MESSAGE];
        let n = self.state.write_message(&[], &mut buffer)?;
        buffer.truncate(n);
        Ok(buffer)
    }

    /// Reads the other side's handshake message.
    pub fn read(&mut self, message: &[u8]) -> Result<(), PairingError> {
        let mut buffer = vec![0u8; MAX_NOISE_MESSAGE];
        self.state
            .read_message(message, &mut buffer)
            .map_err(|_| PairingError::HandshakeFailed)?;
        Ok(())
    }

    /// Finishes: returns the encrypted session and the peer's long-term
    /// public key (to remember after pairing).
    pub fn finish(self) -> Result<(Session, Vec<u8>), PairingError> {
        let peer = self
            .state
            .get_remote_static()
            .map(<[u8]>::to_vec)
            .ok_or(PairingError::HandshakeFailed)?;
        Ok((
            Session {
                transport: self.state.into_transport_mode()?,
            },
            peer,
        ))
    }
}

/// An encrypted session. Large payloads are split into Noise-sized frames.
pub struct Session {
    transport: TransportState,
}

/// Plaintext per frame (Noise max minus the 16-byte tag).
pub const FRAME_PLAINTEXT: usize = MAX_NOISE_MESSAGE - 16;

impl Session {
    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<Vec<u8>>, PairingError> {
        let mut frames = Vec::new();
        let chunks: Vec<&[u8]> = if plaintext.is_empty() {
            vec![&[]]
        } else {
            plaintext.chunks(FRAME_PLAINTEXT).collect()
        };
        for chunk in chunks {
            let mut buffer = vec![0u8; chunk.len() + 16];
            let n = self.transport.write_message(chunk, &mut buffer)?;
            buffer.truncate(n);
            frames.push(buffer);
        }
        Ok(frames)
    }

    pub fn open(&mut self, frame: &[u8]) -> Result<Vec<u8>, PairingError> {
        let mut buffer = vec![0u8; frame.len()];
        let n = self
            .transport
            .read_message(frame, &mut buffer)
            .map_err(|_| PairingError::HandshakeFailed)?;
        buffer.truncate(n);
        Ok(buffer)
    }
}

/// A finished handshake: the session and the peer's long-term public key.
pub type Finished = (Session, Vec<u8>);

/// Runs a handshake between two in-process sides (tests and loopback).
pub fn run_handshake(
    mut initiator: Handshake,
    mut responder: Handshake,
) -> Result<(Finished, Finished), PairingError> {
    while !(initiator.is_finished() && responder.is_finished()) {
        if initiator.is_my_turn() {
            let message = initiator.write()?;
            responder.read(&message)?;
        } else {
            let message = responder.write()?;
            initiator.read(&message)?;
        }
    }
    Ok((initiator.finish()?, responder.finish()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replica::{Replica, VersionVector};
    use crate::wire;

    #[test]
    fn qr_code_round_trip() {
        let code = PairingCode::new("Thandi's PC: lounge", "192.168.1.20:47811");
        let text = code.to_qr_text();
        assert!(text.starts_with("protea-pair:1:Thandi%27s%20PC%3A%20lounge:192.168.1.20:47811:"));
        assert_eq!(PairingCode::parse(&text).unwrap(), code);
        for bad in [
            "http://evil",
            "protea-pair:2:x:1.2.3.4:1:00",
            "protea-pair:1:x:noport:00",
            &text[..text.len() - 2],
            &text.replace("Thandi%27s", "Thandi%2"),
        ] {
            assert!(PairingCode::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn pairing_then_sessions_then_sync() {
        let pc = Identity::generate().unwrap();
        let phone = Identity::generate().unwrap();
        let code = PairingCode::new("PC", "10.0.0.2:47811");

        // Pairing: the phone scanned the code.
        let ((_, pc_key_seen_by_phone), (_, phone_key_seen_by_pc)) = run_handshake(
            Handshake::pairing(&phone, &code, true).unwrap(),
            Handshake::pairing(&pc, &code, false).unwrap(),
        )
        .unwrap();
        assert_eq!(pc_key_seen_by_phone, pc.public);
        assert_eq!(phone_key_seen_by_pc, phone.public);

        // A later session with the remembered keys carries a sync message.
        let ((mut phone_session, _), (mut pc_session, _)) = run_handshake(
            Handshake::session(&phone, &pc_key_seen_by_phone, true).unwrap(),
            Handshake::session(&pc, &phone_key_seen_by_pc, false).unwrap(),
        )
        .unwrap();
        let mut phone_state = Replica::new(2);
        phone_state.set_setting("mode", "office", 10);
        let mut pc_state = Replica::new(1);
        let message = wire::encode(
            phone_state.version_vector(),
            &phone_state.changes_since(pc_state.version_vector()),
        );
        let frames = phone_session.seal(message.as_bytes()).unwrap();
        assert!(frames.iter().all(|f| !f.windows(6).any(|w| w == b"office")));
        let mut received = Vec::new();
        for frame in &frames {
            received.extend(pc_session.open(frame).unwrap());
        }
        let (seen, changes) = wire::decode(std::str::from_utf8(&received).unwrap()).unwrap();
        pc_state.apply(&changes, &seen, 20);
        assert_eq!(pc_state.setting("mode"), Some("office"));
        assert!(pc_state.changes_since(&VersionVector::default()).len() == 1);
    }

    #[test]
    fn wrong_code_fails_the_handshake() {
        let pc = Identity::generate().unwrap();
        let phone = Identity::generate().unwrap();
        let shown = PairingCode::new("PC", "10.0.0.2:47811");
        let guessed = PairingCode::new("PC", "10.0.0.2:47811");
        assert!(run_handshake(
            Handshake::pairing(&phone, &guessed, true).unwrap(),
            Handshake::pairing(&pc, &shown, false).unwrap(),
        )
        .is_err());
    }

    #[test]
    fn unpaired_device_cannot_open_a_session() {
        let pc = Identity::generate().unwrap();
        let phone = Identity::generate().unwrap();
        let stranger = Identity::generate().unwrap();
        // The PC only knows the phone's key; the stranger pretends.
        assert!(run_handshake(
            Handshake::session(&stranger, &pc.public, true).unwrap(),
            Handshake::session(&pc, &phone.public, false).unwrap(),
        )
        .is_err());
    }

    #[test]
    fn tampered_and_replayed_frames_are_rejected() {
        let a = Identity::generate().unwrap();
        let b = Identity::generate().unwrap();
        let ((mut sa, _), (mut sb, _)) = run_handshake(
            Handshake::session(&a, &b.public, true).unwrap(),
            Handshake::session(&b, &a.public, false).unwrap(),
        )
        .unwrap();
        let mut frames = sa.seal(b"hello").unwrap();
        let good = frames[0].clone();
        frames[0][0] ^= 1;
        assert!(sb.open(&frames[0]).is_err());

        let ((mut sa, _), (mut sb, _)) = run_handshake(
            Handshake::session(&a, &b.public, true).unwrap(),
            Handshake::session(&b, &a.public, false).unwrap(),
        )
        .unwrap();
        let frame = sa.seal(b"hello").unwrap().remove(0);
        assert_eq!(sb.open(&frame).unwrap(), b"hello");
        assert!(sb.open(&frame).is_err(), "replay");
        let _ = good;
    }

    #[test]
    fn large_messages_are_split_into_frames() {
        let a = Identity::generate().unwrap();
        let b = Identity::generate().unwrap();
        let ((mut sa, _), (mut sb, _)) = run_handshake(
            Handshake::session(&a, &b.public, true).unwrap(),
            Handshake::session(&b, &a.public, false).unwrap(),
        )
        .unwrap();
        let payload = vec![7u8; FRAME_PLAINTEXT * 2 + 10];
        let frames = sa.seal(&payload).unwrap();
        assert_eq!(frames.len(), 3);
        let mut out = Vec::new();
        for frame in frames {
            out.extend(sb.open(&frame).unwrap());
        }
        assert_eq!(out, payload);
    }
}
