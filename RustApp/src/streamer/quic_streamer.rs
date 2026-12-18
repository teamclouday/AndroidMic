use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use bytes::Bytes;
use prost::Message;
use tokio::time::timeout;

use iroh::{
    Endpoint, EndpointAddr, EndpointId, SecretKey,
    endpoint::{Connection, presets},
};

use crate::{
    audio::process::ProcessCache,
    config::{AudioFormat, ConnectionMode},
    streamer::{
        AudioPacketMessage, CHECK_2, WriteError,
        message::{AudioPacketMessageOrdered, MessageWrapper, message_wrapper::Payload},
    },
};

use super::{AudioStream, ConnectError, StreamerMsg, StreamerTrait};

const MAX_WAIT_TIME: Duration = Duration::from_millis(1500);

const ALPN: &[u8] = b"my-audio-stream/1";

/// A packet this far behind the expected one means the phone restarted
/// its sequence.
const SEQUENCE_RESTART_GAP: u32 = 100;

/// Don't try to fill gaps bigger than this number of packets with silence.
const MAX_LOST_PACKETS: u32 = 50;

pub struct QuicStreamer {
    endpoint: Endpoint,
    connection: Option<Connection>,
    remote_addr: Option<SocketAddr>,
    stream_config: AudioStream,
    is_listening: bool,
    /// Sequence number of the next packet we expect.
    next_sequence: Option<u32>,
    process_cache: ProcessCache,
}

impl QuicStreamer {
    pub async fn new(
        ip: IpAddr,
        port: u16,
        secret_key: SecretKey,
        stream_config: AudioStream,
    ) -> Result<Self, ConnectError> {
        let builder = Endpoint::builder(presets::N0)
            .alpns(vec![ALPN.to_vec()])
            .bind_addr((ip, port))
            .map_err(|e| ConnectError::Iroh(e.to_string()))?
            .secret_key(secret_key);

        let endpoint = builder
            .bind()
            .await
            .map_err(|e| ConnectError::Iroh(e.to_string()))?;

        Ok(Self {
            endpoint,
            connection: None,
            stream_config,
            is_listening: true,
            next_sequence: None,
            remote_addr: None,
            process_cache: ProcessCache::new(),
        })
    }
    /// The public identity of this streamer.
    pub fn endpoint_id(&self) -> EndpointId {
        self.endpoint.id()
    }

    /// The address information that another Iroh endpoint needs
    /// to connect to this streamer.
    pub fn endpoint_addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    /// Accept an incoming QUIC connection.
    async fn accept_connection(&mut self) -> Result<(), ConnectError> {
        let incoming = self
            .endpoint
            .accept()
            .await
            .ok_or_else(|| ConnectError::Iroh("Endpoint has been closed".into()))?;

        let addr = incoming.remote_addr();

        let addr = match addr {
            iroh::endpoint::IncomingAddr::Ip(socket_addr) => Some(socket_addr),
            iroh::endpoint::IncomingAddr::Relay { .. } => None,
            iroh::endpoint::IncomingAddr::Custom(..) => None,
            _ => None,
        };

        let connection = incoming
            .await
            .map_err(|e| ConnectError::Iroh(e.to_string()))?;

        self.connection = Some(connection);
        self.remote_addr = addr;
        self.next_sequence = None;

        Ok(())
    }

    /// Send the handshake response as an independent QUIC datagram.
    fn send_handshake(&self) -> Result<(), ConnectError> {
        let connection = self
            .connection
            .as_ref()
            .ok_or_else(|| ConnectError::Iroh("No active connection".into()))?;

        connection
            .send_datagram(Bytes::copy_from_slice(CHECK_2.as_bytes()))
            .map_err(|e| ConnectError::Iroh(e.to_string()))?;

        Ok(())
    }

    fn disconnect(&mut self) {
        self.connection = None;
        self.next_sequence = None;
        self.process_cache.clear();
        self.is_listening = true;
        self.remote_addr = None;
    }

    /// Process one decoded audio packet.
    fn process_packet(
        &mut self,
        packet: AudioPacketMessageOrdered,
    ) -> Result<Option<StreamerMsg>, ConnectError> {
        let sequence = packet.sequence_number;

        let Some(packet) = packet.audio_packet else {
            return Ok(None);
        };

        if let Some(expected) = self.next_sequence {
            if sequence < expected && expected - sequence < SEQUENCE_RESTART_GAP {
                // Its slot was already played. Playing it now would
                // shift everything after it.
                debug!("dropped late packet {sequence} (expected {expected})");
                return Ok(None);
            }

            let lost = sequence.wrapping_sub(expected);

            if sequence > expected && lost <= MAX_LOST_PACKETS {
                debug!("{lost} packets lost before {sequence}");

                let frames = packet.buffer.len()
                    / (packet.channel_count.max(1) as usize
                        * AudioFormat::from_android_format(packet.audio_format)
                            .map(|f| f.sample_size())
                            .unwrap_or(2));

                self.stream_config
                    .push_silence(frames * lost as usize, packet.sample_rate);
            }
        }

        self.next_sequence = Some(sequence.wrapping_add(1));

        let buffer_size = packet.buffer.len();
        let sample_rate = packet.sample_rate;

        match self
            .stream_config
            .process_audio_packet(packet, &mut self.process_cache)
        {
            Ok(Some(buffer)) => {
                debug!("Received {} bytes over Iroh", buffer_size);

                Ok(Some(StreamerMsg::UpdateAudioWave {
                    data: AudioPacketMessage::to_wave_data(&buffer, sample_rate),
                }))
            }
            _ => Ok(None),
        }
    }

    /// Receive and process one QUIC datagram.
    async fn receive_packet(&mut self) -> Result<Option<StreamerMsg>, ConnectError> {
        let result = {
            let connection = self
                .connection
                .as_ref()
                .ok_or_else(|| ConnectError::Iroh("No active connection".into()))?;

            timeout(Duration::from_secs(1), connection.read_datagram()).await
        };

        let datagram = match result {
            Ok(Ok(datagram)) => datagram,

            // No audio data received during this interval.
            Err(_) => return Ok(None),

            // Connection closed or datagram reception failed.
            Ok(Err(e)) => {
                debug!("Iroh connection closed: {e}");
                self.disconnect();

                let (ip, port, endpoint_id) = self.listening_infos();
                return Ok(Some(StreamerMsg::Listening {
                    ip,
                    port,
                    endpoint_id,
                }));
            }
        };

        let packet = MessageWrapper::decode(datagram)
            .map_err(|e| ConnectError::WriteError(WriteError::Deserializer(e)))?;

        let message = match packet.payload {
            Some(Payload::AudioPacket(packet)) => self.process_packet(packet)?,

            Some(Payload::Connect(_)) => {
                self.send_handshake()?;
                None
            }

            None => None,
        };

        // Preserve the original behavior: the first valid application
        // message transitions the streamer from Listening to Connected.
        if self.is_listening {
            self.is_listening = false;

            let (ip, port, endpoint_id) = self.connected_infos();

            Ok(Some(StreamerMsg::Connected {
                ip,
                port,
                endpoint_id,
                mode: ConnectionMode::Quic,
            }))
        } else {
            Ok(message)
        }
    }

    fn listening_infos(&self) -> (Option<IpAddr>, Option<u16>, Option<String>) {
        let addrs = self.endpoint_addr().addrs;

        let address = addrs.first().and_then(|addr| match addr {
            iroh::TransportAddr::Relay(_relay_url) => None,
            iroh::TransportAddr::Ip(socket_addr) => Some(socket_addr),
            iroh::TransportAddr::Custom(_custom_addr) => None,
            _ => None,
        });

        let ip = address.map(|s| s.ip());
        let port = address.map(|s| s.port());

        let endpoint_id = Some(self.endpoint_id().to_string());

        (ip, port, endpoint_id)
    }

    fn connected_infos(&self) -> (Option<IpAddr>, Option<u16>, Option<String>) {
        let ip = self.remote_addr.map(|s| s.ip());
        let port = self.remote_addr.map(|s| s.port());

        let endpoint_id = Some(self.endpoint_id().to_string());

        (ip, port, endpoint_id)
    }
}

impl Drop for QuicStreamer {
    fn drop(&mut self) {
        let endpoint = self.endpoint.clone();
        self.connection = None;

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                endpoint.close().await;
            });
        }
    }
}

impl StreamerTrait for QuicStreamer {
    fn reconfigure_stream(&mut self, stream_config: AudioStream) {
        self.stream_config = stream_config;
        self.process_cache.clear();
    }

    fn status(&self) -> StreamerMsg {
        if self.is_listening {
            let (ip, port, endpoint_id) = self.listening_infos();
            StreamerMsg::Listening {
                ip,
                port,
                endpoint_id,
            }
        } else {
            let (ip, port, endpoint_id) = self.connected_infos();
            StreamerMsg::Connected {
                ip,
                port,
                endpoint_id,
                mode: ConnectionMode::Quic,
            }
        }
    }

    async fn next(&mut self) -> Result<Option<StreamerMsg>, ConnectError> {
        // Accept a new connection when no peer is connected.
        if self.connection.is_none() {
            self.accept_connection().await?;

            // The QUIC connection is established, but the application
            // handshake still needs to arrive.
            return Ok(None);
        }

        self.receive_packet().await
    }
}

#[cfg(test)]
mod test {
    use std::str::FromStr;

    use iroh::SecretKey;

    use crate::{
        audio::{
            AudioPacketFormat, AudioProcessParams,
            playout::{self},
        },
        config::Config,
        streamer::{AudioStream, StreamerTrait, quic_streamer::QuicStreamer},
    };

    #[tokio::test]
    #[ignore = "local connection"]
    async fn test_connection() {
        let secret =
            SecretKey::from_str("bbb0eabc7b46582cfa4120d45a187441acc4c91568bb704392dcfc4c2c679402")
                .unwrap();

        let (buff, _) = playout::channel(100);

        let config = AudioStream::new(
            buff,
            AudioProcessParams::new(AudioPacketFormat::default(), Config::default()),
            false,
        );

        let mut streamer = QuicStreamer::new("192.168.1.79".parse().unwrap(), 5556, secret, config)
            .await
            .unwrap();

        dbg!(&streamer.status());

        let msg = streamer.next().await;

        dbg!(&msg);
    }
}
