//! Protea's smart-home bridge.
//!
//! Protea speaks MQTT 3.1.1 ([`mqtt`], [`client`]) to a broker on the home
//! network and understands the Tasmota topic conventions used by most
//! low-cost plugs and relays ([`devices`]). Standard library only.
//!
//! Matter is not supported yet: it needs the Matter SDK (C++) and
//! commissioning hardware; see docs/IMPLEMENTATION-STATUS.md.

pub mod client;
pub mod devices;
pub mod mqtt;
