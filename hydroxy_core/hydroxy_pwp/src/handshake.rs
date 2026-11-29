use anyhow::{Context, Result};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use crate::errors::PeerWireProtocolError;

const PROTOCOL_HANDSHAKE_STRING: &'static str = "BitTorrent protocol";

#[derive(Debug, Clone)]
pub struct Handshake {
    pub reserved: [u8; 8],
    pub info_hash: [u8; 20],
    pub peer_id: [u8; 20],
}

impl Handshake {
    pub fn new(info_hash: [u8; 20], peer_id: [u8; 20]) -> Self {
        let mut reserved = [0u8; 8];
        // BEP 10: Extension Protocol bit (20th bit from right of 64-bit reserved field, i.e., byte 5, bit 0x10)
        reserved[5] |= 0x10;
        // BEP 05: DHT Protocol bit (last bit of the 8-byte reserved field, i.e., byte 7, bit 0x01)
        reserved[7] |= 0x01;
        // BEP 06: Fast Extension bit (3rd least-significant bit of last reserved byte, i.e., byte 7, bit 0x04)
        reserved[7] |= 0x04;
        Self {
            reserved,
            info_hash,
            peer_id,
        }
    }

    pub fn supports_extensions(&self) -> bool {
        (self.reserved[5] & 0x10) != 0
    }

    pub fn supports_dht(&self) -> bool {
        (self.reserved[7] & 0x01) != 0
    }

    pub fn supports_fast(&self) -> bool {
        (self.reserved[7] & 0x04) != 0
    }

    pub fn to_bytes(&self) -> [u8; 68] {
        let mut buffer = [0u8; 68];
        // Protocol String Length [ 1 Byte ]
        buffer[0] = PROTOCOL_HANDSHAKE_STRING.len() as u8;
        // Protocol Handshake String [ 19 Bytes]
        buffer[1..20].copy_from_slice(PROTOCOL_HANDSHAKE_STRING.as_bytes());
        // {20 to 28} 8 Bytes reserved (used for extensions like BEP 10 Extension Protocol / DHT / PEX).
        buffer[20..28].copy_from_slice(&self.reserved);
        // Info Hash will take 20 Bytes {28 to 48}
        buffer[28..48].copy_from_slice(&self.info_hash);
        // Peer ID will take next 20 Bytes {48 to 68}
        buffer[48..68].copy_from_slice(&self.peer_id);
        buffer
    }

    pub fn from_bytes(bytes_buffer: &[u8; 68]) -> Result<Self, PeerWireProtocolError> {
        if bytes_buffer[0] != PROTOCOL_HANDSHAKE_STRING.len() as u8 {
            return Err(PeerWireProtocolError::InvalidProtocolLength(
                PROTOCOL_HANDSHAKE_STRING.len() as u8,
                bytes_buffer[0],
            ));
        }

        if &bytes_buffer[1..20] != PROTOCOL_HANDSHAKE_STRING.as_bytes() {
            return Err(PeerWireProtocolError::InvalidHandshakeBytes(
                "Error validating Protocol String".into(),
            ));
        }

        let mut reserved = [0u8; 8];
        let mut info_hash = [0u8; 20];
        let mut peer_id = [0u8; 20];

        reserved.copy_from_slice(&bytes_buffer[20..28]);
        info_hash.copy_from_slice(&bytes_buffer[28..48]);
        peer_id.copy_from_slice(&bytes_buffer[48..68]);

        Ok(Handshake {
            reserved,
            info_hash,
            peer_id,
        })
    }

    pub async fn do_handshake(
        self,
        tcp_stream: &mut TcpStream,
    ) -> Result<Handshake, PeerWireProtocolError> {
        // let out_going_handshake = Handshake::new(self.info_hash, self.peer_id);
        tcp_stream
            .write_all(
                // out_going_handshake
                &self.to_bytes(),
            )
            .await
            .map_err(|e| PeerWireProtocolError::NetIOError(e.to_string()))?;

        let mut response_buffer = [0u8; 68];
        tcp_stream
            .read_exact(&mut response_buffer)
            .await
            .context("Failed to read TCP Handshake from peer.")
            .map_err(|e| PeerWireProtocolError::NetIOError(e.to_string()))?;

        let incomming_handshake = Handshake::from_bytes(&response_buffer)?;

        if incomming_handshake.info_hash != self.info_hash {
            return Err(PeerWireProtocolError::HandshakeFailed);
        }

        if incomming_handshake.peer_id == self.peer_id {
            return Err(PeerWireProtocolError::SelfConnection);
        }

        Ok(incomming_handshake)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_handshake_reserved_bits_and_roundtrip() {
        let info_hash = [0xAB; 20];
        let peer_id = [0xCD; 20];
        let hs = Handshake::new(info_hash, peer_id);

        assert!(hs.supports_extensions());
        assert!(hs.supports_dht());
        assert!(hs.supports_fast());
        assert_eq!(hs.reserved[5] & 0x10, 0x10);
        assert_eq!(hs.reserved[7] & 0x01, 0x01);
        assert_eq!(hs.reserved[7] & 0x04, 0x04);

        let wire = hs.to_bytes();
        let decoded = Handshake::from_bytes(&wire).unwrap();
        assert_eq!(decoded.info_hash, info_hash);
        assert_eq!(decoded.peer_id, peer_id);
        assert!(decoded.supports_extensions());
        assert!(decoded.supports_dht());
        assert!(decoded.supports_fast());

        // Peer without BEP 0006 bit set
        let mut legacy_wire = wire;
        legacy_wire[27] &= !0x04;
        let legacy = Handshake::from_bytes(&legacy_wire).unwrap();
        assert!(!legacy.supports_fast());
        assert!(legacy.supports_dht());
    }

    #[tokio::test]
    async fn test_do_handshake_rejects_self_connection() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let info_hash = [0x42; 20];
        let same_peer_id = [0x99; 20];

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 68];
            stream.read_exact(&mut buf).await.unwrap();
            let reply = Handshake::new(info_hash, same_peer_id);
            stream.write_all(&reply.to_bytes()).await.unwrap();
        });

        let mut client = TcpStream::connect(addr).await.unwrap();
        let res = Handshake::new(info_hash, same_peer_id)
            .do_handshake(&mut client)
            .await;

        assert!(matches!(res, Err(PeerWireProtocolError::SelfConnection)));
        server.await.unwrap();
    }
}
