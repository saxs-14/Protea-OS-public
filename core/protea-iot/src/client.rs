//! A small blocking MQTT client over TCP.
//!
//! It runs as the signed-in user and talks to a broker on the local
//! network (for example Mosquitto on a home server). It does not listen
//! for connections. Plain MQTT is not encrypted, so it is meant for the
//! home network only and should use broker credentials; see
//! THREAT-MODEL.md.

use crate::mqtt::{decode, encode, DecodeError, Packet};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

#[derive(Debug)]
pub enum ClientError {
    Io(io::Error),
    Protocol(DecodeError),
    Refused(u8),
    Unexpected(&'static str),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::Io(e) => write!(f, "network error: {e}"),
            ClientError::Protocol(e) => e.fmt(f),
            ClientError::Refused(code) => write!(
                f,
                "broker refused the connection ({})",
                match code {
                    1 => "protocol version",
                    2 => "client id",
                    3 => "server unavailable",
                    4 => "bad user name or password",
                    5 => "not authorised",
                    _ => "unknown reason",
                }
            ),
            ClientError::Unexpected(what) => write!(f, "unexpected reply from broker: {what}"),
        }
    }
}

impl From<io::Error> for ClientError {
    fn from(e: io::Error) -> Self {
        ClientError::Io(e)
    }
}

impl From<DecodeError> for ClientError {
    fn from(e: DecodeError) -> Self {
        ClientError::Protocol(e)
    }
}

/// A message received on a subscribed topic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub topic: String,
    pub payload: Vec<u8>,
}

/// Most messages kept while waiting; beyond this the oldest is dropped.
pub const MAX_PENDING: usize = 1024;

pub struct Client {
    stream: TcpStream,
    buffer: Vec<u8>,
    next_id: u16,
    /// Messages that arrived while waiting for an acknowledgement.
    pending: VecDeque<Message>,
}

impl Client {
    pub fn connect(
        address: impl ToSocketAddrs,
        client_id: &str,
        credentials: Option<(&str, &str)>,
        keep_alive_secs: u16,
    ) -> Result<Self, ClientError> {
        let address = address
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no address"))?;
        let stream = TcpStream::connect_timeout(&address, Duration::from_secs(10))?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        stream.set_nodelay(true)?;
        let mut client = Client {
            stream,
            buffer: Vec::new(),
            next_id: 1,
            pending: VecDeque::new(),
        };
        client.send(&Packet::Connect {
            client_id: client_id.to_string(),
            username: credentials.map(|(u, _)| u.to_string()),
            password: credentials.map(|(_, p)| p.as_bytes().to_vec()),
            keep_alive_secs,
        })?;
        match client.receive()? {
            Packet::ConnAck { return_code: 0, .. } => Ok(client),
            Packet::ConnAck { return_code, .. } => Err(ClientError::Refused(return_code)),
            _ => Err(ClientError::Unexpected("expected CONNACK")),
        }
    }

    fn send(&mut self, packet: &Packet) -> Result<(), ClientError> {
        self.stream.write_all(&encode(packet))?;
        Ok(())
    }

    fn packet_id(&mut self) -> u16 {
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).unwrap_or(1);
        id
    }

    /// Reads the next packet (blocking up to the read timeout).
    fn receive(&mut self) -> Result<Packet, ClientError> {
        loop {
            if let Some((packet, used)) = decode(&self.buffer)? {
                self.buffer.drain(..used);
                return Ok(packet);
            }
            let mut chunk = [0u8; 4096];
            let n = self.stream.read(&mut chunk)?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "broker closed").into());
            }
            self.buffer.extend_from_slice(&chunk[..n]);
        }
    }

    pub fn subscribe(&mut self, filters: &[&str]) -> Result<(), ClientError> {
        let packet_id = self.packet_id();
        self.send(&Packet::Subscribe {
            packet_id,
            filters: filters.iter().map(|f| (f.to_string(), 1)).collect(),
        })?;
        loop {
            match self.receive()? {
                Packet::SubAck {
                    packet_id: id,
                    return_codes,
                } if id == packet_id => {
                    if return_codes.contains(&0x80) {
                        return Err(ClientError::Unexpected("subscription refused"));
                    }
                    return Ok(());
                }
                // Retained messages can arrive before the SUBACK: keep them.
                packet @ Packet::Publish { .. } => self.queue(packet)?,
                Packet::PingResp => {}
                _ => return Err(ClientError::Unexpected("expected SUBACK")),
            }
        }
    }

    /// Publishes with QoS 1 and waits for the broker's acknowledgement.
    pub fn publish(
        &mut self,
        topic: &str,
        payload: &[u8],
        retain: bool,
    ) -> Result<(), ClientError> {
        let packet_id = self.packet_id();
        self.send(&Packet::Publish {
            topic: topic.to_string(),
            payload: payload.to_vec(),
            qos: 1,
            retain,
            packet_id: Some(packet_id),
        })?;
        loop {
            match self.receive()? {
                Packet::PubAck(id) if id == packet_id => return Ok(()),
                // Messages that arrive while we wait are kept, not lost.
                packet @ Packet::Publish { .. } => self.queue(packet)?,
                Packet::PingResp => {}
                _ => return Err(ClientError::Unexpected("expected PUBACK")),
            }
        }
    }

    /// Acknowledges an incoming message (QoS 1) and turns it into a
    /// [`Message`].
    fn accept(&mut self, packet: Packet) -> Result<Option<Message>, ClientError> {
        let Packet::Publish {
            topic,
            payload,
            packet_id,
            qos,
            ..
        } = packet
        else {
            return Ok(None);
        };
        if qos > 0 {
            if let Some(id) = packet_id {
                self.send(&Packet::PubAck(id))?;
            }
        }
        Ok(Some(Message { topic, payload }))
    }

    fn queue(&mut self, packet: Packet) -> Result<(), ClientError> {
        if let Some(message) = self.accept(packet)? {
            if self.pending.len() == MAX_PENDING {
                self.pending.pop_front();
            }
            self.pending.push_back(message);
        }
        Ok(())
    }

    /// Waits for the next message on a subscribed topic, acknowledging it.
    /// Returns None on timeout (call [`Client::ping`] to keep alive).
    pub fn next_message(&mut self, timeout: Duration) -> Result<Option<Message>, ClientError> {
        if let Some(message) = self.pending.pop_front() {
            return Ok(Some(message));
        }
        self.stream.set_read_timeout(Some(timeout))?;
        let result = loop {
            match self.receive() {
                Ok(packet @ Packet::Publish { .. }) => break self.accept(packet),
                Ok(Packet::PingResp) => continue,
                Ok(_) => break Err(ClientError::Unexpected("unexpected packet")),
                Err(ClientError::Io(e))
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    break Ok(None)
                }
                Err(e) => break Err(e),
            }
        };
        self.stream
            .set_read_timeout(Some(Duration::from_secs(10)))?;
        result
    }

    pub fn ping(&mut self) -> Result<(), ClientError> {
        self.send(&Packet::PingReq)
    }

    pub fn disconnect(mut self) -> Result<(), ClientError> {
        self.send(&Packet::Disconnect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mqtt::topic_matches;
    use std::net::TcpListener;
    use std::thread;

    /// A one-client broker: accepts a connection, answers CONNECT,
    /// SUBSCRIBE and PUBLISH, and echoes publishes back to matching
    /// subscriptions, as a real broker would.
    fn fake_broker(password: &'static str) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = Vec::new();
            let mut filters: Vec<String> = Vec::new();
            loop {
                let packet = loop {
                    if let Some((packet, used)) = decode(&buffer).unwrap() {
                        buffer.drain(..used);
                        break Some(packet);
                    }
                    let mut chunk = [0u8; 1024];
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break None,
                        Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                    }
                };
                let reply = |p: &Packet, s: &mut TcpStream| s.write_all(&encode(p)).unwrap();
                match packet {
                    None | Some(Packet::Disconnect) => return,
                    Some(Packet::Connect { password: p, .. }) => {
                        let ok = p.as_deref() == Some(password.as_bytes());
                        reply(
                            &Packet::ConnAck {
                                session_present: false,
                                return_code: if ok { 0 } else { 4 },
                            },
                            &mut stream,
                        );
                        if !ok {
                            return;
                        }
                    }
                    Some(Packet::Subscribe {
                        packet_id,
                        filters: f,
                    }) => {
                        let codes = f.iter().map(|(_, q)| *q).collect();
                        filters.extend(f.into_iter().map(|(t, _)| t));
                        reply(
                            &Packet::SubAck {
                                packet_id,
                                return_codes: codes,
                            },
                            &mut stream,
                        );
                    }
                    Some(Packet::Publish {
                        topic,
                        payload,
                        packet_id,
                        ..
                    }) => {
                        if let Some(id) = packet_id {
                            reply(&Packet::PubAck(id), &mut stream);
                        }
                        if filters.iter().any(|f| topic_matches(f, &topic)) {
                            reply(
                                &Packet::Publish {
                                    topic,
                                    payload,
                                    qos: 0,
                                    retain: false,
                                    packet_id: None,
                                },
                                &mut stream,
                            );
                        }
                    }
                    Some(Packet::PingReq) => reply(&Packet::PingResp, &mut stream),
                    Some(_) => {}
                }
            }
        });
        (address, handle)
    }

    #[test]
    fn connect_subscribe_publish_receive() {
        let (address, broker) = fake_broker("pw");
        let mut client = Client::connect(&address, "protea-pc", Some(("home", "pw")), 30).unwrap();
        client.subscribe(&["stat/+/POWER"]).unwrap();
        client.publish("stat/geyser/POWER", b"OFF", false).unwrap();
        client.publish("tele/geyser/LWT", b"Online", false).unwrap();
        let message = client
            .next_message(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(message.topic, "stat/geyser/POWER");
        assert_eq!(message.payload, b"OFF");
        client.ping().unwrap();
        // The LWT message did not match; only the ping reply comes back.
        assert_eq!(
            client.next_message(Duration::from_millis(200)).unwrap(),
            None
        );
        client.disconnect().unwrap();
        broker.join().unwrap();
    }

    #[test]
    fn wrong_password_is_reported() {
        let (address, broker) = fake_broker("right");
        let error = Client::connect(&address, "protea-pc", Some(("home", "wrong")), 30)
            .err()
            .unwrap();
        assert!(matches!(error, ClientError::Refused(4)));
        assert_eq!(
            error.to_string(),
            "broker refused the connection (bad user name or password)"
        );
        broker.join().unwrap();
    }
}
