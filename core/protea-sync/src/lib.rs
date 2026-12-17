//! Protea cross-device sync.
//!
//! Each device keeps a full [`Replica`] of the shared state (settings and
//! playlists) and edits it offline. Every change is stamped with a
//! hybrid logical clock ([`hlc`]); merging two replicas keeps, for each
//! value, the change with the larger stamp. Because merging is
//! commutative, associative and idempotent, devices that have seen the
//! same changes hold the same state, whatever order the changes arrived
//! in. Devices exchange only what the other has not seen
//! ([`Replica::changes_since`]).
//!
//! Devices find each other by scanning a QR code ([`pairing`]) that
//! carries a one-time secret; the Noise handshake that follows proves both
//! sides saw the same code, and every later message is encrypted.

pub mod hlc;
pub mod pairing;
pub mod replica;
pub mod wire;

pub use hlc::{Clock, Stamp};
pub use replica::{Change, Replica, VersionVector};
